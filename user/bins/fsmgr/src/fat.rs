//! fat.rs —— FAT12 / FAT16 落盘读写层（消费 `berry-fatfs` 纯编解码 + vblk 块服务）。
//! 2026-12-03 起放开 FAT16 挂载与动态缓冲：init 挂载门 = `bps==512` +
//! `fat_table_covers_clusters`（同时护 FAT12 与 FAT16，拒自不一致畸形 BPB）+ 三动态缓冲帽
//! （FAT ≤ 128KiB / 根目录 ≤ 32KiB / 单簇 ≤ 32KiB，支持至 2GiB FAT16 卷与 1024 根项）；
//! 小卷（1MiB 冒烟盘）按 BPB 实长只占约 3.5KiB。拒面统一走 diag("geom") RAM-only 降级。
//!
//! 拓扑（svcmgr A-5 预拉序）：vblk 由 svcmgr **先于本服务**拉起且自验已过
//! （BLKD 门），blk 服务端端 blk_a 经本服务的 env 块 extras[2] 交付（libc
//! `blk_h()`）——本层是 vblk 的**唯一 client**（blkproto 严格串行 RPC，无
//! 回复抢答面）。eager init：服务启动即定几何、整读 FAT0 + 根目录；此后数据 GET
//! 按簇读盘（单簇缓存，顺序读零重复 RPC）。
//!
//! 分层路由（A-6 + C-0 刀 3 + 2026-12-03）：`name_to_fat11` 认的 8.3 大写名 → FAT 层
//! （盘上真文件）；其余（小写/多段等 RAM 名）→ RAM 树（berry-fstree）——
//! 名字空间按构造隔离，同一名字按写法天然只命中一层。**多段 NUL 路径的
//! FAT 面只读**（刀 3）：`DATA\0NOTE.TXT` 逐段走查——中段须目录（DIR 属性
//! 项即目录文件、簇链 = 子项表）、中段文件 = Miss（fstree 同义）；写面
//! （PUT/TRUNC/staging/UNLINK/MKDIR）自 2026-12-03 起也落盘：全大写 8.3 路径的文件在
//! 根目录或任意深的 FAT 子目录里都可建、写、读、删，MKDIR 建真目录（`.`/`..` 齐全）、
//! rmdir 删空目录（非空回 ST_NOEMPTY）——小写名仍按构造留在 RAM 覆盖层；盘上同名
//! 目录作文件写目标 = ST_BAD（类型冲突）。**staging + TRUNC 即 commit**（与
//! bsh fs_put 的「分片 PUT + 尾随 TRUNC」协议恰合）：PUT 分片累积进单一
//! staging 槽、TRUNC(len) 触发落盘（近原子——commit 前读者只见旧版/无文
//! 件）；跨名写自动先 commit 旧槽（bsh 串行 client 每段重定向一个目标）。
//! GET 先 staging 后盘（读到正在写的文件）；LIST = RAM 名 + FAT 名（含
//! 目录名）+ 未落盘的 staging 名；READDIR 分页（2026-11-29 分页刀）：根面
//! 的 FAT 段与子目录面各按「第 start 个可见项起装满一页」出页（纯核 =
//! berry-fatfs `dir_scan`——跳过/影子/终结项的项序规则在那边，宿主可测；
//! 本层只管簇链走查、单簇缓存与 staging 尾项）。
//!
//! C-2 刀 2：STATFS 卷级真值——几何取 BPB，空闲簇数 = **盘面** FAT0 整读
//! 计数（`count_free_clusters`）+ dirty 缓存（commit 写路径失效、STATFS 重
//! 建后清位）；无卷面（盘缺席/init 降级）在分派层回 ST_NOENT（fat 族无盘
//! 语义同款）。
//!
//! commit 序（crash 窗口 v1 文档化——FAT 无原子多扇区写）：**工作副本**
//! fat2/root2 上先定目录槽（同名覆写 / 空槽 / 子目录只剩末簇最后一项时先给
//! 目录接一个清零簇并落盘；根满或目录满 = ST_FULL，此时盘面未动）→ collect 旧链
//! →（旧链标记未释放下）分配新链（防重用）→ 写数据扇区（簇尾零填）→ 释放旧链
//! → 写双 FAT（只写改动过的扇区）→ 写目录项（根目录 = 镜像整扇区写回；子目录 =
//! 该项所在扇区读改写）→ 回读对账 → 全过才安装内存态。
//!
//! 建目录序（2026-12-03）：新目录自己的首簇先落盘（`.` 指自己、`..` 指父目录首簇、
//! 其余清零）→ 父目录的槽（可能要先接清零簇）→ 双 FAT → 父目录里的目录项并回读。
//! 中途掉电最坏是一截没人指的零簇，父目录里没有这一项。
//! 任一步失败 = 内存态零变化（client 重 PUT 重试）；盘上只多孤儿数据簇
//! （FAT/根未更新的写入，无簇号泄漏）。掉电落在「FAT 已写、根未写」窗口
//! = 单文件可坏（旧链已释放仍被根引用）——跨文件不传染，覆写路径下次
//! commit 自愈（旧链从盘面 collect 到 Free 即止；B4 修复：该自愈有洞——
//! 窗口内旧首簇盘面 FAT 已 Free，② 升序分配会把它复用进新链（单文件覆
//! 写负载下成新链头；一般负载可中段复用/不复用），④ 再无条件释放 = 打掉
//! 新链成员成毒环（每次重试 commit 重演、结构性不可恢复），修法 = ④ 跳过
//! ∈ 新链的簇（成员制，自愈不依赖头部复用），见 commit 步 ④ 注）；v1 接
//! 受，journaling 非本阶段面。
//!
//! **撕裂态的跨文件面（2026-12-08 更正）**：上面「跨文件不传染」原先不成立——撕裂
//! 文件的旧首簇在盘面是 Free，之后新建的文件 / 目录会首适配拿到它（两条目录项同指
//! 一簇）；撕裂文件被覆写「自愈」时释放的就是新文件的簇（拿去当目录簇的话，顺着
//! 目录链一路收），再有一次分配它归了第三者。修法在**挂载**这一头（commit 序不
//! 动）：[`Fat::pin_orphaned_refs`] 把「目录项指着、盘面却判 Free」的簇在内存 FAT
//! 里钉成已占——共享从一开始就建不成，撕裂文件自己照旧覆写 / 删除即自愈。
//!
//! **写事务闲置自动落盘（2026-12-01）**：暂存槽里的事务离最近一次写入满
//! `IDLE_FLUSH_NS`（500 毫秒）没续写，服务就替主人把它落盘、把槽让出来——活着的
//! 写者攥着事务不放（写到一半被挂起的应用、忘了关的写句柄）时，别的写者原先要等
//! 到帽（90 秒）才失败，现在最多多等这半秒。主人带着原事务号回来再写，新事务的
//! 底稿取这个文件在盘上的现内容（续写读回）、换发新事务号；落盘之后这个文件被别
//! 的写者重写过的，这一次写回 `ST_CONFLICT`（续下去会是两家的半截拼成的一个文
//! 件）。落过盘的事务记在 `FlushLog` 里（事务号、名、落盘之后这个文件的提交序号
//! ——每次 commit 加一、按文件记：根目录文件按槽，子目录里的文件按路径键）。闲置落盘
//! 之后盘上是写到一半的内容，此刻掉电就留半截（刀前这种情形盘上留着旧版）。
//!
//! 会话纪律（bsh fs_rpc 同款）：**收侧**超时/错码 = 会话毒化（迟到应答会
//! 错配下一请求 → 静默错数据；确定性降级 ST_BAD loud 优于无告警错数据）；
//! 发送侧失败不毒化（请求未离表）。卷定位 = 探测 {LBA0, LBA16, MBR FAT 分区} +
//! BPB `hidden` 一致性对账（mkfat 传统盘与 `--data` 盘恒 @16、hidden=16；标准
//! MBR 盘按首 FAT 分区 LBA 落位，容许 BPB.hidden==0 归一为分区起点）。

use berry_blkproto::{encode_request, parse_reply, OP_READ, OP_WRITE, SECTOR_SZ, ST_OK};
use berry_fatfs::{
    count_free_clusters, dir_cluster_is_empty, dir_entries, dir_entry, dir_find, dir_free_slot,
    dir_scan, encode_dir_entry, encode_file_entry, fat11_display, fat_entry, fat_eoc, fat_set,
    fat_table_covers_clusters, find_free_cluster, init_dir_cluster, mbr_fat_lba, name_to_fat11,
    parse_bpb, parse_fat_path, Bpb, DirFile, DirKind, DirScan, DirSlot, FatBits, FatEntry,
    FAT_PATH_SEGS_MAX,
};
use berry_fsproto::{
    encode_reply_get, encode_reply_statfs,
    write_txn::{
        decide, held_now, idle_deadline, idle_due, lease_alive, resume_stale, seq_victim, FlushLog,
        TxnKey, IDLE_FLUSH_NS, WAct,
    },
    staging_capacity, CHUNK, FILE_SIZE_MAX, LIST_MAX, Statfs, ST_BAD, ST_BUSY, ST_CONFLICT, ST_FULL,
    ST_EXISTS, ST_NOEMPTY, ST_NOENT, TYPE_DIR, TYPE_FILE, DirPage,
};
use berry_sys::{
    berry_channel_recv, berry_channel_send, berry_clock_read, berry_handle_close,
    berry_handle_duplicate, berry_object_wait_one, berry_vmo_commit, berry_vmo_create,
    berry_process_get_exit_code, berry_vmo_read, berry_vmo_write, Handle, RIGHT_READ,
    RIGHT_TRANSFER, RIGHT_WRITE, SIGNAL_READABLE, SIGNAL_WRITABLE, BERRY_ERR_AGAIN,
    BERRY_ERR_BUSY, CLOCK_MONOTONIC,
};

use crate::trap;

/// blk RPC 帽（send 侧 EBUSY 重臂 / 应答等待）：vblk 已过自验门在服务，
/// 10s 宽帽。
const RPC_CAP_NS: u64 = 10 * 1_000_000_000;
/// RPC bounce VMO 尺寸：单扇区 512，但 commit 按页粒度（BLKD 实踩——
/// commit 512 只授 0 页）。
const VMO_SZ: u64 = 4096;
/// FAT0 动态副本帽（2026-12-03 FAT16 扩容：128KiB = 256 扇区，覆盖全部 65524 个
/// FAT16 簇 → 支持至 2GiB 卷；按 BPB 实长分配，小卷仍只占 1KiB）。
const FAT_CAP: usize = 131_072;
/// 根目录动态副本帽（32KiB = 64 扇区 → 最多 1024 个根目录项；小卷仍只占 512B）。
const ROOT_CAP: usize = 32_768;
/// 单簇缓存帽（32KiB = spc ≤ 64，覆盖标准 FAT16 簇宽；小卷仍只占 2KiB）。
const CLUS_CAP: usize = 32_768;

/// 目录簇链走查帽（resolve/readdir/写子目录——环状 FAT 钉死；16 簇在 2KiB 簇下
/// 是 1024 项、在 32KiB 簇下是 16384 项）。
const DIR_CHAIN_MAX: u32 = 16;

/// GET 兜底结果（RAM 未命中后的 FAT 面三态 + 命中）。
pub enum GetRes {
    /// 命中（rep 已落字，值为应答长）。
    Served(usize),
    /// 不在 FAT（含非 FAT 名字空间）——调用方回落 ST_NOENT。
    Miss,
    /// 文件在盘上但超出协议文件尺寸帽（ST_FULL 诚实降级 ≠ NOENT）。
    Full,
    /// 命中的是目录（类型冲突——调用方回 ST_BAD，fstree IsDir 同义）。
    IsDir,
    /// 服务面坏（会话毒化 / 链断 / RPC 失败）。
    Bad,
}

/// FAT 面路径解析结果（读面，C-0 刀 3）。
enum FatPath {
    /// 终段是文件（簇链可 serve）。
    File(DirFile),
    /// 终段是目录（size 恒 0；first_clus = 子项表簇链头）。
    Dir(DirFile),
    /// 路径不在 FAT（非 8.3 段 / 中段文件 / 未命中）。
    Noent,
    /// 走查坏（会话毒化 / RPC 失败 / 链断）。
    Bad,
}

/// 目录簇链扫描结果（resolve 走查内部）。
enum ChainScan {
    Found(DirKind),
    Missing,
    Bad,
}

/// v2 STAT/LOOKUP 的 FAT 回落结果（刀 2 起单段、刀 3 起多段泛化）。
pub enum FatStat {
    /// (type, size)——文件 (TYPE_FILE, size) / 目录 (TYPE_DIR, 0)。
    Ok(u8, u32),
    /// 非 FAT 名或盘上无此路径。
    Noent,
    /// 走查坏（多段链面：会话毒化 / RPC 失败 / 链断）。
    Bad,
}

/// v2 READDIR 的 FAT 回落结果（刀 3；2026-11-29 分页刀起一页一答）。
pub enum FatList {
    /// 一页已落调用方的页；true = 目录里还有没进页的项（more）。
    Names(bool),
    /// 路径不在 FAT。
    Noent,
    /// 路径是文件（非目录）。
    NotDir,
    /// 走查坏（会话毒化 / RPC 失败 / 链断）。
    Bad,
}

/// STATFS 的 FAT 应答结果（C-2 刀 2——无卷面在分派层：`fat==None` →
/// ST_NOENT，与 fat 族无盘语义一致）。
pub enum FatStatfs {
    /// 应答已落 rep（值为应答长）。
    Served(usize),
    /// 服务面坏（会话毒化 / RPC 失败 / FAT 畸形计数拒——诚实 ST_BAD，
    /// 服务不死纪律）。
    Bad,
}

/// FAT 层 PUT 分片结果（None = 非 FAT 名——调用方回落 RAM 通道）。
pub enum StageRes {
    /// 已入 staging 槽（TRUNC 点 commit 落盘）。
    Staged,
    /// 拒（st 直接回 client：ST_FULL/ST_BAD）。
    Deny(u8),
}

/// 目录引用：根目录区，或某个子目录的簇链（首簇）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DirRef {
    Root,
    Chain(u32),
}

/// 目录项槽位：根目录区的第 idx 项，或簇 `clus` 里的第 idx 项。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Root(usize),
    Cluster { clus: u32, idx: usize },
}

impl Slot {
    /// 根目录槽 → 槽号；子目录槽 → `usize::MAX`（它不走根目录那一路补账）。
    const fn root_index(self) -> usize {
        match self {
            Slot::Root(i) => i,
            Slot::Cluster { .. } => usize::MAX,
        }
    }
}

/// 子目录文件提交序号表的条数帽（满了淘汰最旧的一条，**闲置落盘记录表里在册的键
/// 不淘汰**）。记录表只有 16 条，在册的事务至多 16 个——32 条够它们全都对得上号，
/// 淘汰时总找得到不在册的（[`Fat::record_seq`]）。
const SUB_SEQ_CAP: usize = 32;

/// 暂存槽里的一个写事务（见 [`Fat::staging`]）。
struct Staged {
    /// 目标：文件的整条 8.3 路径（根目录文件一段；`WORK\0A.LOG` 两段）。
    key: TxnKey,
    /// 所在目录（开事务时定下——之后的分片续写不必再走目录链）。
    parent: DirRef,
    /// 攒着的内容（落盘时整件写回；≤ `FILE_SIZE_MAX` = 1 MiB，扩容走 [`grow_zero`]）。
    buf: Vec<u8>,
    /// 事务号（非零）。
    xid: u32,
    /// 主人的 Process 句柄（0 = 主人不明——写者没带自身句柄，如开机手搭的
    /// svcmgr；这种事务按租期判活）。
    proc: Handle,
    /// 最近一次写入的时刻（单调时钟）：闲置到点落盘、主人不明的事务算租期，都看它。
    touch_ns: u64,
    /// 闲置落盘接连失败的次数（下一次再试的间隔按它加倍；主人一续写就清零）。
    flush_fail: u32,
}

/// FAT12/FAT16 读写层（单例，fsmgr main 持有；缓冲按卷 BPB 动态定容）。
pub struct Fat {
    /// blk 服务端端（blk_a 经 env 块迁移，本表唯一持有）。
    h: Handle,
    /// RPC bounce VMO（本体常驻本表；每请求 dup 别名随行迁移，driver 用后
    /// close——blkproto client 契约）。
    vmo: Handle,
    /// 会话活性（false = 收侧曾超时/错码，FAT 面此后确定性 ST_BAD）。
    sess_ok: bool,
    /// 卷几何（bps==512、FAT 表覆盖全部簇与三缓冲容量帽已在 init 断言）。
    bpb: Bpb,
    fat: Vec<u8>,
    root: Vec<u8>,
    cache: Vec<u8>,
    /// 单簇缓存当前簇号（0 = 无效——簇号域 ≥ 2）。
    cache_clus: u32,
    /// 单槽 staging（FAT 名的 PUT 分片累积；TRUNC = commit 触发点）。
    staging: Option<Staged>,
    /// 下一个写事务号（单调发号，非零；回绕跳 0）。
    next_xid: u32,
    /// 替主人落过盘的事务的记录（闲置落盘刀）：事务号、名、落盘之后这个文件的
    /// 提交序号——主人回来续写时据此判「盘上还是它落的那一版」。
    flushed: FlushLog,
    /// 下一个提交序号（每次 commit / unlink 成功加一；0 留给「未落过盘」）。
    commit_seq: u32,
    /// 每个根目录槽里的文件最近一次被本服务落盘的提交序号（按槽记，长度 = root_entries）。
    fseq: Vec<u32>,
    /// 子目录里的文件最近一次被本服务落盘的提交序号（按目标键记的小环形表，
    /// 至多 [`SUB_SEQ_CAP`] 条——根目录文件走 `fseq`）。
    subseq: Vec<(TxnKey, u32)>,
    /// 续写被拒的累计次数（诊断行的节流计数：逢 2 的幂打一行）。
    conflict_n: u32,
    /// 写请求被回忙的累计次数（诊断行的节流计数：逢 2 的幂打一行）。
    busy_n: u32,
    /// 挂载对账钉住的簇（[`Fat::pin_orphaned_refs`]）：内存 FAT 里已占、盘面仍 Free。
    /// 只给 STATFS 用——盘面真值把它们算成空闲，上报时扣掉。
    pinned: Vec<u32>,
    /// STATFS 空闲簇缓存脏位（init 首读 + commit/mkdir/unlink 失效）。
    free_dirty: bool,
    /// 缓存的空闲簇数（仅 !free_dirty 时有效）。
    free_cache: u32,
    /// FAT 落盘欠账（扇区）：[`Self::write_fat_delta`] 写过、却还没有被
    /// [`Self::install_fat`] 认下的扇区——写半途失败的（盘面可能不完整、两份不一致），
    /// 或写全了但调用方其后的步骤失败、没装回工作副本的（盘面超前于内存：提交会留下
    /// 「旧链已放、新链已占、目录项还指旧首簇」的撕裂态，重挂即丢数据）。下一次落盘
    /// 无条件按内存真值重写它们（只重写「这次改过的」扇区补不到：之后的落盘可能只动
    /// 别的扇区，分叉就永久留在盘上，重挂后被当成真相）。
    owed_sectors: Vec<u64>,
    /// FAT 落盘欠账（簇链）：删除面已经把目录项在盘面标删、放链的 FAT 却没写成的那条链
    /// 的首簇。这条链在内存镜像与盘面都还占着，下一次落盘先在工作副本上补放。
    owed_chains: Vec<u32>,
    /// 目录项落盘欠账（根目录槽）：[`Self::dir_patch_entry`] 把根目录里的那一项写出去
    /// 之后**回读**失败的槽——写没落盘不可知，而内存认的是旧项（失败的调用方没装回
    /// 工作副本；根目录有内存镜像 [`Self::root`]，它就是真相）。补欠账时按镜像重写整扇区。
    owed_root_slots: Vec<usize>,
    /// 目录项落盘欠账（子目录槽）：(槽, 内存认的旧项, 失败那次写出去的新项)。子目录
    /// 没有内存镜像（只有单簇缓存），所以把两项都记下：补欠账时盘上仍是那个新项才写回
    /// 旧项；盘上已是旧项（那一次写没落）这笔作废。
    owed_entries: Vec<(Slot, [u8; 32], [u8; 32])>,
}

/// eager init：vmo bounce → 探测卷（LBA0 / LBA16 / MBR FAT 分区）→ 整读 FAT0 + 根目录。
/// 同时支持 FAT12 与 FAT16（按 BPB 几何动态分配缓冲）。失败 = None（RAM-only 降级）。
pub fn init(h: Handle) -> Option<Fat> {
    if h == 0 {
        return None; // 拓扑未交付块设备端（无 vblk 面）——静默 RAM-only
    }
    let mut vmo = 0 as Handle;
    if berry_vmo_create(VMO_SZ, 0, &mut vmo) != 0
        || vmo == 0
        || berry_vmo_commit(vmo, 0, VMO_SZ) != 0
    {
        diag("vmo");
        return None;
    }
    // 卷定位：先探 LBA0（超级软盘卷 hidden==0；若无有效 BPB 则记下 MBR 里的 FAT12/16
    // 分区起点），次探 LBA16（mkfat 带 16 扇区 vblk 保留区的传统盘 hidden==16），
    // 再探 MBR FAT 分区（如 LBA2048，容许 BPB.hidden == part_lba 或 0，统一归一为 part_lba）。
    let mut boot = [0u8; SECTOR_SZ];
    let mut bpb: Option<Bpb> = None;
    let mut rpc_failed = false;
    let mut mbr_lba: Option<u64> = None;
    if rpc_read(h, vmo, 0, &mut boot) != RpcRes::Ok {
        rpc_failed = true;
    } else if let Some(g) = parse_bpb(&boot) {
        if g.hidden == 0 {
            bpb = Some(g);
        } else {
            mbr_lba = mbr_fat_lba(&boot).map(|v| v as u64);
        }
    } else {
        mbr_lba = mbr_fat_lba(&boot).map(|v| v as u64);
    }
    if bpb.is_none() && !rpc_failed {
        if rpc_read(h, vmo, 16, &mut boot) != RpcRes::Ok {
            rpc_failed = true;
        } else if let Some(g) = parse_bpb(&boot) {
            if g.hidden == 16 {
                bpb = Some(g);
            }
        }
    }
    if bpb.is_none() && !rpc_failed {
        if let Some(plba) = mbr_lba {
            if plba != 0 && plba != 16 {
                if rpc_read(h, vmo, plba, &mut boot) != RpcRes::Ok {
                    rpc_failed = true;
                } else if let Some(mut g) = parse_bpb(&boot) {
                    if g.hidden as u64 == plba || g.hidden == 0 {
                        g.hidden = plba as u32;
                        bpb = Some(g);
                    }
                }
            }
        }
    }
    let bpb = match bpb {
        Some(g) => g,
        None => {
            let _ = berry_handle_close(vmo);
            diag(if rpc_failed { "rpc" } else { "bpb" });
            return None;
        }
    };
    let fat_bytes = bpb.fat_sz as usize * SECTOR_SZ;
    let root_bytes = bpb.root_secs as usize * SECTOR_SZ;
    let clus_bytes = bpb.spc as usize * SECTOR_SZ;
    // 消费方断言：bps==512（vblk 单扇区粒度）、FAT 表覆盖全部簇（同时护 FAT12 与
    // FAT16，拒自不一致畸形 BPB）、三动态缓冲均不超帽。
    if bpb.bps != 512
        || !fat_table_covers_clusters(&bpb)
        || fat_bytes == 0
        || fat_bytes > FAT_CAP
        || root_bytes == 0
        || root_bytes > ROOT_CAP
        || clus_bytes == 0
        || clus_bytes > CLUS_CAP
    {
        let _ = berry_handle_close(vmo);
        diag("geom");
        return None;
    }
    let mut fat_buf = vec![0u8; fat_bytes];
    let mut root_buf = vec![0u8; root_bytes];
    let mut sec = [0u8; SECTOR_SZ];
    let base = bpb.hidden as u64 + bpb.fat_sector as u64;
    for i in 0..bpb.fat_sz as u64 {
        if rpc_read(h, vmo, base + i, &mut sec) != RpcRes::Ok {
            let _ = berry_handle_close(vmo);
            diag("rpc");
            return None;
        }
        let o = i as usize * SECTOR_SZ;
        fat_buf[o..o + SECTOR_SZ].copy_from_slice(&sec);
    }
    let base = bpb.hidden as u64 + bpb.root_sector as u64;
    for i in 0..bpb.root_secs as u64 {
        if rpc_read(h, vmo, base + i, &mut sec) != RpcRes::Ok {
            let _ = berry_handle_close(vmo);
            diag("rpc");
            return None;
        }
        let o = i as usize * SECTOR_SZ;
        root_buf[o..o + SECTOR_SZ].copy_from_slice(&sec);
    }
    let root_entries = bpb.root_entries as usize;
    let mut fat = Fat {
        h,
        vmo,
        sess_ok: true,
        bpb,
        fat: fat_buf,
        root: root_buf,
        cache: vec![0u8; clus_bytes],
        cache_clus: 0,
        staging: None,
        next_xid: 1,
        flushed: FlushLog::new(),
        commit_seq: 1,
        fseq: vec![0u32; root_entries],
        subseq: Vec::new(),
        conflict_n: 0,
        busy_n: 0,
        free_dirty: true, // 首读走 STATFS 路径统一重建（单一重读实现）
        free_cache: 0,
        pinned: Vec::new(),
        owed_sectors: Vec::new(),
        owed_chains: Vec::new(),
        owed_root_slots: Vec::new(),
        owed_entries: Vec::new(),
    };
    // 挂载对账（撕裂态防护——见 [`Fat::pin_orphaned_refs`]）：目录项还指着的簇
    // 此后不会被分配给别人。一致的盘零命中。
    fat.pin_orphaned_refs();
    Some(fat)
}

/// init 失败诊断（console 一行——链断级事件，`FAT ok` 缺失是 smoke 面，
/// 人读得懂的原因先行）。
/// wire 路径 → 写事务目标键（只收全大写 8.3 路径；其余 None——这类路径留在 RAM 覆盖层）。
fn txn_key_of(path: &[u8]) -> Option<TxnKey> {
    let mut segs = [[0u8; 11]; FAT_PATH_SEGS_MAX];
    let n = parse_fat_path(path, &mut segs)?;
    TxnKey::from_bytes(segs[..n].as_flattened())
}

/// 目标键的父目录的 wire 路径（各段显示名以 NUL 相接——`resolve` 的入参形）。根目录
/// 文件的父是根（空片）。
fn key_wire_parent(key: &TxnKey) -> Vec<u8> {
    let b = key.as_bytes();
    let mut out = Vec::new();
    for i in 0..key.depth().saturating_sub(1) {
        if i > 0 {
            out.push(0);
        }
        let mut n11 = [0u8; 11];
        n11.copy_from_slice(&b[i * 11..i * 11 + 11]);
        let mut tmp = [0u8; 12];
        if let Some(dn) = fat11_display(&n11, &mut tmp) {
            out.extend_from_slice(&tmp[..dn]);
        }
    }
    out
}

/// 目标键的可打印形（`WORK/A.LOG`；根目录文件就是 8.3 显示名）。
fn key_text(key: &TxnKey) -> String {
    let b = key.as_bytes();
    let mut out = String::new();
    for i in 0..key.depth() {
        if i > 0 {
            out.push('/');
        }
        out.push_str(&name_text(&b[i * 11..i * 11 + 11]));
    }
    out
}

/// 8.3 名的可打印形（`A.LOG`、`SETTINGS.CFG`——主名补位的空格去掉，中间补一个点；
/// 不是 UTF-8 的字节按「?」显示）——诊断行用。
fn name_text(n11: &[u8]) -> String {
    let (base, ext) = n11.split_at(8.min(n11.len()));
    let base = core::str::from_utf8(base).unwrap_or("?").trim_end();
    let ext = core::str::from_utf8(ext).unwrap_or("").trim_end();
    if ext.is_empty() {
        base.to_string()
    } else {
        format!("{base}.{ext}")
    }
}

fn diag(why: &str) {
    println!("fsmgr: fat init failed: {why}");
}

/// RPC 单读结果三态（毒化判定归调用方）。
#[derive(PartialEq, Eq)]
enum RpcRes {
    /// ST_OK 且数据已收割进 out。
    Ok,
    /// 干净失败（请求未离表 / 应答已收但非 OK）——会话仍同步，不毒化。
    Fail,
    /// 会话不可知（应答帽超时 / recv 错码）——迟到应答会错配下一请求。
    Poison,
}

/// 严格串行 RPC 读一扇区（svcmgr blk_rpc 同形、只读面）：dup VMO 别名随
/// send 迁移（EBUSY → wait WRITABLE 重臂；非 EBUSY 失败 = 别名未 take，
/// 显式回收防表槽泄漏）→ 应答帽 wait READABLE → recv 恰 1B → ST_OK 才
/// 从 VMO 收割。
fn rpc_read(h: Handle, vmo: Handle, lba: u64, out: &mut [u8; SECTOR_SZ]) -> RpcRes {
    let mut req = [0u8; 16];
    let n = match encode_request(&mut req, OP_READ, lba) {
        Some(n) => n,
        None => return RpcRes::Fail, // 扇区域恒合法——编码失败 = 调用方 bug 面
    };
    let mut dup = 0 as Handle;
    // TRANSFER 保位：别名随请求 channel_send 迁交 vblk（send 随行预检执法；
    // dup 只紧不松须显式保位）。
    if berry_handle_duplicate(vmo, RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER, &mut dup) != 0 {
        return RpcRes::Fail;
    }
    let hs = [dup];
    loop {
        let s = berry_channel_send(h, req.as_ptr(), n, hs.as_ptr(), 1);
        if s == 0 {
            break;
        }
        if s != BERRY_ERR_BUSY {
            let _ = berry_handle_close(dup); // 未被 take——回收
            return RpcRes::Fail;
        }
        let mut obs = 0u64;
        let _ = berry_object_wait_one(h, SIGNAL_WRITABLE, now() + RPC_CAP_NS, &mut obs);
        // 超时重臂（常驻服务不自杀——真死由应答帽判）
    }
    let mut obs = 0u64;
    if berry_object_wait_one(h, SIGNAL_READABLE, now() + RPC_CAP_NS, &mut obs) != 0 {
        return RpcRes::Poison; // 应答帽到点：请求在途，会话状态不可知
    }
    let mut rep = [0u8; 8];
    let mut nb = rep.len();
    let mut nh = 0usize;
    if berry_channel_recv(h, rep.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh) != 0 {
        return RpcRes::Poison;
    }
    if parse_reply(&rep[..nb]) != Some(ST_OK) {
        return RpcRes::Fail; // ST_RANGE/ST_BAD/野值：应答已收，会话仍干净
    }
    if berry_vmo_read(vmo, out.as_mut_ptr(), 0, SECTOR_SZ) != 0 {
        return RpcRes::Fail;
    }
    RpcRes::Ok
}

/// 严格串行 RPC 写一扇区（rpc_read 的写侧镜像）：数据**先**入 VMO 本体
/// （driver 收别名后才从别名读——send 后再写 = driver 可能读旧字节）→
/// dup 别名随 send 迁移（EBUSY → wait WRITABLE 重臂；非 EBUSY 失败 = 别名
/// 未 take，显式回收防表槽泄漏）→ 应答帽 → ST_OK。
fn rpc_write(h: Handle, vmo: Handle, lba: u64, src: &[u8; SECTOR_SZ]) -> RpcRes {
    let mut req = [0u8; 16];
    let n = match encode_request(&mut req, OP_WRITE, lba) {
        Some(n) => n,
        None => return RpcRes::Fail, // 扇区域恒合法——编码失败 = 调用方 bug 面
    };
    if berry_vmo_write(vmo, src.as_ptr(), 0, SECTOR_SZ) != 0 {
        return RpcRes::Fail; // 数据未离表——干净失败，不毒化
    }
    let mut dup = 0 as Handle;
    // TRANSFER 保位：别名随请求 channel_send 迁交 vblk（send 随行预检执法；
    // dup 只紧不松须显式保位）。
    if berry_handle_duplicate(vmo, RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER, &mut dup) != 0 {
        return RpcRes::Fail;
    }
    let hs = [dup];
    loop {
        let s = berry_channel_send(h, req.as_ptr(), n, hs.as_ptr(), 1);
        if s == 0 {
            break;
        }
        if s != BERRY_ERR_BUSY {
            let _ = berry_handle_close(dup); // 未被 take——回收
            return RpcRes::Fail;
        }
        let mut obs = 0u64;
        let _ = berry_object_wait_one(h, SIGNAL_WRITABLE, now() + RPC_CAP_NS, &mut obs);
        // 超时重臂（常驻服务不自杀——真死由应答帽判）
    }
    let mut obs = 0u64;
    let ws = berry_object_wait_one(h, SIGNAL_READABLE, now() + RPC_CAP_NS, &mut obs);
    if ws != 0 {
        return RpcRes::Poison; // 应答帽到点：请求在途，会话状态不可知
    }
    let mut rep = [0u8; 8];
    let mut nb = rep.len();
    let mut nh = 0usize;
    if berry_channel_recv(h, rep.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh) != 0 {
        return RpcRes::Poison;
    }
    if parse_reply(&rep[..nb]) != Some(ST_OK) {
        return RpcRes::Fail; // ST_RANGE/ST_BAD/野值：应答已收，会话仍干净
    }
    RpcRes::Ok
}

impl Fat {
    /// GET：多段路径走 FAT 子目录链（刀 3 读面）；单段 = staging 优先
    /// （读到正在写的文件；staged 名不经盘——会话毒化下也照常服务，数据
    /// 在内存）→ 盘上 FAT 面 + 簇界分片服务（chunk = 协议窗、文件尾、簇
    /// 界三取小——dlen < CHUNK 合法，more 链由 client 侧 off 前进收敛）。
    pub fn handle_get(&mut self, name: &[u8], off: u32, rep: &mut [u8; 256], txid: u32) -> GetRes {
        // 暂存槽里正有这条路径的写事务：读到的是正在写的内容（根目录与子目录同律）。
        if let Some(s) = self.staging.as_ref() {
            if txn_key_of(name).is_some_and(|k| k == s.key) {
                return self.serve_slice(&s.buf, off, rep, txid);
            }
        }
        if name.contains(&0) {
            // 多段：子目录走查（FAT 子目录写入刀起多段 PUT/TRUNC 也走 FAT 层——
            // 全大写 8.3 路径且父目录是盘上目录；暂存槽的那一支已在上面拦下）。
            return match self.resolve(name) {
                FatPath::File(f) => {
                    if f.size as usize > FILE_SIZE_MAX {
                        return GetRes::Full;
                    }
                    self.serve(&f, off as usize, f.size as usize, rep, txid)
                }
                FatPath::Dir(_) => GetRes::IsDir, // 目录不是读面（类型冲突）
                FatPath::Noent => GetRes::Miss,
                FatPath::Bad => GetRes::Bad,
            };
        }
        let n11 = match name_to_fat11(name) {
            Some(n) => n,
            None => return GetRes::Miss, // RAM 名字空间（小写等）——非 FAT 面
        };
        if !self.sess_ok {
            return GetRes::Bad;
        }
        match self.find_root(&n11) {
            Some(DirKind::File(f)) => {
                if f.size as usize > FILE_SIZE_MAX {
                    return GetRes::Full;
                }
                self.serve(&f, off as usize, f.size as usize, rep, txid)
            }
            // 单段 8.3 目录名：类型冲突（ST_BAD）而非 NOENT——fstree read
            // 的 IsDir 同义（刀 3）。
            Some(DirKind::Dir(_)) => GetRes::IsDir,
            _ => GetRes::Miss, // 未命中（Skip/End 不作名匹配面）
        }
    }

    /// 回忙的可观察面（串口一行）：累计次数逢 2 的幂打一行——谁在等谁、
    /// 等了多久一眼可见，客户端退避重试再密也不刷屏。
    fn note_busy(&mut self, waiter: &TxnKey) {
        self.busy_n = self.busy_n.wrapping_add(1);
        if self.busy_n.is_power_of_two() {
            let slot = self.staging.as_ref();
            println!(
                "fsmgr: write busy x{} ({}) txn {} held by {}",
                self.busy_n,
                key_text(waiter),
                slot.map(|s| s.xid).unwrap_or(0),
                slot.map(|s| key_text(&s.key)).unwrap_or_else(|| "?".to_string())
            );
        }
    }

    /// 死主人留在槽里的残留被回收（串口一行，每次都打——稀有且要紧：
    /// 有进程写到一半死了）。
    fn note_reclaim(&self) {
        if let Some(s) = self.staging.as_ref() {
            println!(
                "fsmgr: write slot reclaimed: owner exited (txn {}, {}, {} bytes)",
                s.xid,
                key_text(&s.key),
                s.buf.len()
            );
        }
    }

    /// 槽里的事务（判法的输入）：`Some((事务号, 目标键字节))`。
    fn slot_view(&self) -> Option<(u32, &[u8])> {
        self.staging.as_ref().map(|s| (s.xid, s.key.as_bytes()))
    }

    /// 槽的主人还活着吗。槽空按活着算。主人有句柄——问内核：没退 → `-EAGAIN`；
    /// 退了 → 0、坏句柄 → `-EBADF`，后两种都算死（回收好过留一个死主人占着
    /// 槽）。主人不明（`proc == 0`：写者没带自身句柄——开机手搭的 svcmgr）
    /// ——没法问，改看租期：超过 [`UNKNOWN_OWNER_LEASE_NS`] 没续写就当死了
    /// （[`lease_alive`]），槽不会被永久占住。
    fn owner_alive(&self) -> bool {
        match self.staging.as_ref() {
            None => true,
            Some(s) if s.proc != 0 => {
                let mut code = 0i32;
                berry_process_get_exit_code(s.proc, &mut code) == BERRY_ERR_AGAIN
            }
            Some(s) => lease_alive(s.touch_ns, now()),
        }
    }

    /// 调用者这次写之后攥着的事务号（写应答的 `now`）——给不碰暂存槽的写
    /// （内存名）用：调用者带来的原样回（见 [`held_now`]）。
    pub fn txn_now(&self, held: u32) -> u32 {
        held_now(self.slot_view(), held)
    }

    /// 发下一个事务号（非零，回绕跳 0）。
    fn take_xid(&mut self) -> u32 {
        let x = self.next_xid;
        self.next_xid = if x == u32::MAX { 1 } else { x + 1 };
        x
    }

    /// 槽里的旧事务落盘让位（主人换目标，或主人已死、由外人接管）：落盘
    /// 成功 → 槽空出、关旧主人的句柄，回 `None`；失败 → 旧槽原样留着
    /// （落盘失败的半截内容不丢），回落盘的状态码。
    fn flush_old(&mut self) -> Option<u8> {
        let old = self.staging.take()?;
        let st = self.commit(&old.key, &old.buf);
        if st == berry_fsproto::ST_OK {
            if old.proc != 0 {
                let _ = berry_handle_close(old.proc);
            }
            None
        } else {
            self.staging = Some(old);
            Some(st)
        }
    }

    /// 开一个新事务（槽此时必须空）：`off` 起写 `data`、前段零填；主人句柄
    /// `proc` 留在槽里（0 = 主人不明）。回新事务号。
    fn open_txn(
        &mut self,
        key: TxnKey,
        parent: DirRef,
        off: u32,
        data: &[u8],
        end: usize,
        proc: Handle,
    ) -> u32 {
        let xid = self.take_xid();
        self.staging = Some(Staged {
            key,
            parent,
            buf: stage_buf(off, data, end),
            xid,
            proc,
            touch_ns: now(),
            flush_fail: 0,
        });
        xid
    }

    /// 开一个事务、底稿取这个文件在盘上的现内容（闲置落盘刀：调用者攥着事务号
    /// ——它的事务被替它落过盘，或它自己换了目标——再从空白写起会把落过盘的
    /// 那一截盖成零）。盘上没有这个文件 = 空白底稿；盘上的文件超协议尺寸帽或
    /// 读不出来（会话毒化/链断）= 诚实拒，不盲写。槽此时必须空。回新事务号。
    fn open_txn_on_disk(
        &mut self,
        key: &TxnKey,
        parent: DirRef,
        off: u32,
        data: &[u8],
        end: usize,
        proc: Handle,
    ) -> Result<u32, u8> {
        let mut buf = match self.dir_lookup(parent, &key.last()) {
            Ok(Some((_, DirKind::File(f)))) => {
                if f.size as usize > FILE_SIZE_MAX {
                    return Err(ST_FULL);
                }
                self.read_all(&f).ok_or(ST_BAD)?
            }
            Ok(Some(_)) => return Err(ST_BAD), // 同名目录——类型冲突
            Ok(None) => Vec::new(),
            Err(st) => return Err(st),
        };
        grow_zero(&mut buf, end); // off 超盘上现长 = 零填充扩容（PUT 语义）
        buf[off as usize..end].copy_from_slice(data);
        let xid = self.take_xid();
        self.staging = Some(Staged {
            key: *key,
            parent,
            buf,
            xid,
            proc,
            touch_ns: now(),
            flush_fail: 0,
        });
        Ok(xid)
    }

    /// 槽里的事务闲置到点了吗（服务循环拿它当等待期限的上界——到点要醒来落盘）。
    pub fn idle_deadline(&self) -> Option<u64> {
        match self.staging.as_ref() {
            Some(s) if self.sess_ok => Some(idle_deadline(s.touch_ns)),
            // 落不了盘（块设备会话已断）就没有要醒来做的事——给一个已过的期限会让
            // 服务循环空转。
            _ => None,
        }
    }

    /// 闲置落盘：槽里的事务离最近一次写入满 `IDLE_FLUSH_NS` 就替主人落盘、把槽
    /// 让出来，并记一笔（事务号、目标、落盘之后这个文件的提交序号）。服务循环每
    /// 转一圈调一次（空转醒来也调）。回 true = 这一次落了盘。
    ///
    /// 落盘失败（盘满/RPC 失败）槽原样留着，过一阵再试——间隔按接连失败的次数加倍
    /// （半秒、一秒、二秒、四秒封顶），失败行只在次数逢 2 的幂时打：盘真满了的时候
    /// 不空转、不刷屏。块设备会话已断就不试（落不了盘），槽照旧等回收路径。
    pub fn idle_flush(&mut self, now_ns: u64) -> bool {
        let s = match self.staging.as_ref() {
            Some(s) if idle_due(s.touch_ns, now_ns) => s,
            _ => return false,
        };
        let (xid, key, len, idle_ms) = (
            s.xid,
            s.key,
            s.buf.len(),
            now_ns.saturating_sub(s.touch_ns) / 1_000_000,
        );
        if !self.sess_ok {
            return false;
        }
        // 主人已经不在了（死了，或者主人不明的过了租期）：行尾说明——这其实是替死人收尾。
        let owner = match (s.proc != 0, self.owner_alive()) {
            (true, false) => ", owner exited",
            (false, false) => ", lease expired",
            _ => "",
        };
        match self.flush_old() {
            None => {
                let seq = self.file_seq(&key).unwrap_or(0);
                self.flushed.record(xid, key, seq);
                println!(
                    "fsmgr: write txn idle-flushed: (txn {}, {}, {} bytes, idle {} ms{})",
                    xid,
                    key_text(&key),
                    len,
                    idle_ms,
                    owner
                );
                true
            }
            Some(st) => {
                let n = match self.staging.as_mut() {
                    Some(s) => {
                        s.flush_fail = s.flush_fail.saturating_add(1);
                        // 下一次到点 = 现在 + 加倍后的间隔（到点判据是「离 touch 满一个间隔」，
                        // 所以把 touch 挪到「下一次到点减一个间隔」）。
                        let gap = IDLE_FLUSH_NS.saturating_mul(1u64 << s.flush_fail.min(3));
                        s.touch_ns = now_ns.saturating_sub(IDLE_FLUSH_NS).saturating_add(gap);
                        s.flush_fail
                    }
                    None => 0,
                };
                if n.is_power_of_two() {
                    println!(
                        "fsmgr: write txn idle-flush failed: (txn {}, {}, st {}, try {})",
                        xid,
                        key_text(&key),
                        st,
                        n
                    );
                }
                false
            }
        }
    }

    /// 替主人落过盘的事务记进 [`Self::flushed`]：主人日后带着旧事务号回头续写同一个
    /// 目标，靠这一笔判「落盘之后有没有人重写过」（[`Self::resume_conflict`]）。
    fn note_flushed(&mut self, old: Option<(u32, TxnKey)>) {
        if let Some((oxid, okey)) = old {
            let seq = self.file_seq(&okey).unwrap_or(0);
            self.flushed.record(oxid, okey, seq);
        }
    }

    /// 续写撞车：调用者攥着的事务被替它落过盘之后，这个文件又被别的写者重写
    /// 过。续下去落出来的会是两家的半截拼成的一个文件，所以不续。串口一行——
    /// 稀有且要紧，但不顾错一个劲重写的程序会把它刷满，所以按累计次数逢 2 的幂
    /// 打。
    fn resume_conflict(&mut self, held: u32, key: &TxnKey) -> bool {
        let stale = match self.flushed.find(held) {
            Some(r) if r.key == *key => {
                resume_stale(Some(r.seq), self.file_seq(key).unwrap_or(0))
            }
            // 没有这个事务的记录（不是被替它落过盘，或记录已被盖掉），或记录的是
            // 别的文件：无从判，不拦。
            _ => false,
        };
        if stale {
            // 不顾错一个劲重写的程序会把串口刷满——累计次数逢 2 的幂才打一行。
            self.conflict_n = self.conflict_n.wrapping_add(1);
            if self.conflict_n.is_power_of_two() {
                println!(
                    "fsmgr: write txn resume refused: (txn {}, {}) rewritten by another writer after its flush (x{})",
                    held,
                    key_text(key),
                    self.conflict_n
                );
            }
        }
        stale
    }

    /// 根目录槽序：盘上有这个文件 = 它的目录项在 `root` 里的序号。
    fn slot_of(&self, n11: &[u8; 11]) -> Option<usize> {
        for i in 0..self.bpb.root_entries as usize {
            let e = &self.root[i * 32..i * 32 + 32];
            match dir_entry(e) {
                Some(DirKind::File(f)) if &f.name == n11 => return Some(i),
                Some(DirKind::End) => return None,
                _ => {}
            }
        }
        None
    }

    /// 这个文件最近一次被本服务落盘的提交序号（盘上没有 = None）。根目录文件按
    /// 根目录槽记（`fseq`，长度 = root_entries）；子目录里的文件按目标键记在一张
    /// 小环形表里（`subseq`；在册事务的键不会被淘汰，见 [`Self::record_seq`]）。
    fn file_seq(&self, key: &TxnKey) -> Option<u32> {
        if key.depth() == 1 {
            self.slot_of(&key.last()).map(|i| self.fseq[i])
        } else {
            self.subseq.iter().find(|(k, _)| *k == *key).map(|(_, s)| *s)
        }
    }

    /// 记一次落盘（提交或删除）的序号：发号加一，按文件记。根目录文件认
    /// `root_slot`（调用方刚写过的那个槽——删除后按名找不到了）；子目录文件按键。
    fn record_seq(&mut self, key: &TxnKey, root_slot: Option<usize>) {
        let seq = self.commit_seq;
        self.commit_seq = self.commit_seq.wrapping_add(1).max(1);
        if key.depth() == 1 {
            if let Some(i) = root_slot {
                self.fseq[i] = seq;
            }
        } else if let Some(e) = self.subseq.iter_mut().find(|(k, _)| *k == *key) {
            e.1 = seq;
        } else {
            if self.subseq.len() >= SUB_SEQ_CAP {
                // 淘汰最旧的一条**不在闲置落盘记录表里在册的**（判法与它的道理见
                // `write_txn::seq_victim`）。在册的键至多 16 个、表 32 条，总找得到不在册的。
                let victim = seq_victim(&self.subseq, &self.flushed);
                self.subseq.remove(victim);
            }
            self.subseq.push((*key, seq));
        }
    }

    // ---- 目录项表（根目录区 / 子目录簇链）的定位、分配与写回 ----

    /// 目录的簇链（根目录 = 空片）。首簇越域、链断（Free/Bad/保留值）、链长超过
    /// [`DIR_CHAIN_MAX`] 都回 None——写面把 None 当坏卷处理（ST_BAD），不猜。
    fn dir_clusters(&mut self, dir: DirRef) -> Option<Vec<u32>> {
        let chain = match dir {
            DirRef::Root => return Some(Vec::new()),
            DirRef::Chain(c) => c,
        };
        let max = 2 + self.bpb.cluster_count;
        if !self.sess_ok || !(2..max).contains(&chain) {
            return None;
        }
        let mut out = Vec::new();
        let mut c = chain;
        for _ in 0..DIR_CHAIN_MAX {
            out.push(c);
            match fat_entry(&self.fat, c, self.bpb.fat_bits) {
                Some(FatEntry::Next(v)) if (2..max).contains(&v) => c = v,
                Some(FatEntry::Eoc) => return Some(out),
                _ => return None, // Free/Bad/保留值/域外——链断
            }
        }
        None // 链长越帽
    }

    /// 目录项指着的簇在盘面是 Free 的吗？是就在 `fat` 里标成链尾。回「钉了一个」。
    fn pin_if_orphaned(fat: &mut [u8], first: u32, max: u32, bits: FatBits) -> bool {
        (2..max).contains(&first)
            && matches!(fat_entry(fat, first, bits), Some(FatEntry::Free))
            && fat_set(fat, first, fat_eoc(bits), bits).is_some()
    }

    /// 挂载对账：**目录项指着、盘面 FAT 却判 Free 的簇，在内存 FAT 里标成已占（链尾）**，
    /// 记进 [`Fat::pinned`]（STATFS 上报时从盘面真值里扣掉）。
    ///
    /// 成因 = 覆写提交的撕裂态（模块头「FAT 已写、目录项未写」窗）：旧链在盘面已
    /// 释放，目录项还指着旧首簇。此前的说法是「单文件可坏、跨文件不传染、覆写
    /// 自愈」——对不上：此后**新建**的文件会首适配拿到这个簇（撕裂文件的目录项
    /// 与新文件同指一簇）；回头覆写撕裂文件，① 收旧链时它在 FAT 里已属新文件、
    /// 照收，④ 释放的就是新文件的簇；再有一次分配它归了第三者，新文件的内容被
    /// 静默换掉。拿去当目录簇的话更糟：收旧链顺着目录链一路收，整条目录链被释放。
    /// 没卷入那次掉电的文件被毒到（2026-12-08 宿主挂具实跑坐实）。
    ///
    /// 钉住之后这个簇不会被分配出去，共享从一开始就建不成；撕裂文件自己照旧
    /// 「覆写 / 删除即自愈」——那时它确是这簇的唯一主人，释放无副作用。
    ///
    /// 只动内存 FAT，不写盘（下次挂载照样对得出来）。一致的盘上零命中。走查
    /// 根目录镜像与各子目录的簇链（`End` 即停、跳过项不看、去重防环、链长照
    /// [`DIR_CHAIN_MAX`]）；哪个目录读不出来（会话毒化 / 链断）就跳过哪个，不猜。
    fn pin_orphaned_refs(&mut self) {
        let max = 2 + self.bpb.cluster_count;
        let bits = self.bpb.fat_bits;
        let mut pinned: Vec<u32> = Vec::new();
        // 待走查的子目录首簇 / 已走查的——目录图里的环（`..`、畸形盘面）靠去重收口。
        let mut pending: Vec<u32> = Vec::new();
        let mut seen: Vec<u32> = Vec::new();
        let mut e32 = [0u8; 32];
        for i in 0..self.bpb.root_entries as usize {
            e32.copy_from_slice(&self.root[i * 32..i * 32 + 32]);
            let Some((first, is_dir)) = Self::entry_target(&e32) else {
                if matches!(dir_entry(&e32), Some(DirKind::End)) {
                    break;
                }
                continue;
            };
            if Self::pin_if_orphaned(&mut self.fat, first, max, bits) {
                pinned.push(first);
            }
            if is_dir
                && (2..max).contains(&first)
                && !seen.contains(&first)
                && !pending.contains(&first)
            {
                pending.push(first);
            }
        }
        let csz = self.cluster_sz();
        // 旧版目录长簇留下的畸形（见 [`Self::dir_alloc_slot`] 的更正）：终结标记在某一簇的
        // 末格，下一簇首格却是活项——只报数，不写盘（再往那个目录建一项就归位）。
        let mut past_end = 0u32;
        while let Some(dir) = pending.pop() {
            seen.push(dir);
            let Some(clusters) = self.dir_clusters(DirRef::Chain(dir)) else {
                continue; // 链断 / 会话毒化：这个目录对不下去，不猜
            };
            for (k, c) in clusters.iter().enumerate() {
                if !self.load_clus(*c) {
                    break;
                }
                let mut end_at: Option<usize> = None;
                for i in 0..dir_entries(csz) {
                    e32.copy_from_slice(&self.cache[i * 32..i * 32 + 32]);
                    let Some((first, is_dir)) = Self::entry_target(&e32) else {
                        if matches!(dir_entry(&e32), Some(DirKind::End)) {
                            end_at = Some(i);
                            break;
                        }
                        continue;
                    };
                    if Self::pin_if_orphaned(&mut self.fat, first, max, bits) {
                        pinned.push(first);
                    }
                    if is_dir
                        && (2..max).contains(&first)
                        && !seen.contains(&first)
                        && !pending.contains(&first)
                    {
                        pending.push(first);
                    }
                }
                if end_at == Some(dir_entries(csz) - 1)
                    && k + 1 < clusters.len()
                    && self.load_clus(clusters[k + 1])
                    && self.cache[0] != 0
                    && self.cache[0] != 0xE5
                {
                    past_end += 1;
                }
            }
        }
        self.cache_clus = 0; // 走查把簇缓存用掉了：作废
        if !pinned.is_empty() {
            println!(
                "fsmgr: fat mount: {} cluster(s) still referenced by directory entries pinned (torn overwrite)",
                pinned.len()
            );
        }
        if past_end > 0 {
            println!(
                "fsmgr: fat mount: {past_end} entr(y/ies) sit past their directory's end-of-directory marker (older layout; invisible to reads until another entry is created there)"
            );
        }
        self.pinned = pinned;
    }

    /// 一个在册目录项指着哪个簇、是不是目录（终结 / 跳过 / 畸形项 = `None`）。
    fn entry_target(e32: &[u8; 32]) -> Option<(u32, bool)> {
        match dir_entry(e32) {
            Some(DirKind::File(f)) => Some((f.first_clus, false)),
            Some(DirKind::Dir(d)) => Some((d.first_clus, true)),
            _ => None,
        }
    }

    /// 在目录里找名为 `n11` 的项 →（槽位，分类）；没有回 `Ok(None)`；走查坏
    /// （会话毒化 / 链断）回 `Err(ST_BAD)`。根目录走内存镜像，子目录逐簇载入
    /// （单簇缓存）。
    fn dir_lookup(&mut self, dir: DirRef, n11: &[u8; 11]) -> Result<Option<(Slot, DirKind)>, u8> {
        match dir {
            DirRef::Root => {
                for i in 0..self.bpb.root_entries as usize {
                    let e = &self.root[i * 32..i * 32 + 32];
                    match dir_entry(e) {
                        Some(DirKind::End) => return Ok(None),
                        Some(DirKind::File(f)) if &f.name == n11 => {
                            return Ok(Some((Slot::Root(i), DirKind::File(f))))
                        }
                        Some(DirKind::Dir(d)) if &d.name == n11 => {
                            return Ok(Some((Slot::Root(i), DirKind::Dir(d))))
                        }
                        _ => {}
                    }
                }
                Ok(None)
            }
            DirRef::Chain(_) => {
                let Some(clusters) = self.dir_clusters(dir) else {
                    return Err(ST_BAD);
                };
                let csz = self.cluster_sz();
                for c in clusters {
                    if !self.load_clus(c) {
                        return Err(ST_BAD);
                    }
                    if let Some((idx, kind)) = dir_find(&self.cache[..csz], n11) {
                        return Ok(Some((Slot::Cluster { clus: c, idx }, kind)));
                    }
                }
                Ok(None)
            }
        }
    }

    /// 目录里可放新项的槽：先用现成空槽（删除项或终结项处）；可用的只有目录末簇
    /// 的最后一项时，**新项写进这一格**，另给目录接一个清零簇放终结标记；目录满了、
    /// 或链长已到帽而仍没有合适的槽 → `Err(ST_FULL)`。新簇在 `fat2`（调用方的工作
    /// 副本）上分配并接链，清零后**立即落盘**——之后的步骤失败时它只是一截没人
    /// 指的零簇（盘上 FAT 没有它），无害。
    ///
    /// 2026-12-08 更正：原先让目录长簇的那一项被写进**新簇的第 0 格**，终结标记
    /// 留在旧簇末格——按 FAT 规范读盘的（本服务的 `resolve` / READDIR 也一样）到
    /// 终结标记就停，这一项从此看不见：STAT / GET / READDIR 都不认它，直到旧簇末格
    /// 被下一项占掉；盘面上也成了「终结标记之后还有活项」的不规范目录。
    fn dir_alloc_slot(&mut self, dir: DirRef, fat2: &mut [u8]) -> Result<Slot, u8> {
        let Some(clusters) = self.dir_clusters(dir) else {
            return Err(ST_BAD);
        };
        if clusters.is_empty() {
            // 根目录区：定长，满了就是满了。
            return match dir_free_slot(&self.root[..self.root_bytes()]) {
                DirSlot::Reuse(i) | DirSlot::Fresh(i) => Ok(Slot::Root(i)),
                DirSlot::Full => Err(ST_FULL),
            };
        }
        let csz = self.cluster_sz();
        let per = dir_entries(csz);
        // 末簇只剩最后一项可用的那个槽：记下来，新项写在这里。
        let mut tail: Option<(u32, usize)> = None;
        for (k, &c) in clusters.iter().enumerate() {
            if !self.load_clus(c) {
                return Err(ST_BAD);
            }
            match dir_free_slot(&self.cache[..csz]) {
                DirSlot::Reuse(i) => return Ok(Slot::Cluster { clus: c, idx: i }),
                DirSlot::Fresh(i) => {
                    if k + 1 < clusters.len() || i + 1 < per {
                        return Ok(Slot::Cluster { clus: c, idx: i });
                    }
                    tail = Some((c, i));
                    break;
                }
                DirSlot::Full => continue,
            }
        }
        if clusters.len() >= DIR_CHAIN_MAX as usize {
            return Err(ST_FULL);
        }
        let bits = self.bpb.fat_bits;
        let Some(c) = find_free_cluster(fat2, 2, self.bpb.cluster_count, bits) else {
            return Err(ST_FULL);
        };
        if fat_set(fat2, c, fat_eoc(bits), bits).is_none()
            || fat_set(fat2, *clusters.last().unwrap(), c, bits).is_none()
        {
            return Err(ST_BAD);
        }
        if !self.zero_cluster(c) {
            return Err(ST_BAD);
        }
        self.cache_clus = 0; // 新簇此刻才有的内容：缓存里若正是它，作废
        match tail {
            // 新项落旧簇末格，新簇整簇是零——终结标记在它的第 0 格。
            Some((c, i)) => Ok(Slot::Cluster { clus: c, idx: i }),
            // 末簇 64 格全是活项（没有终结标记可让）：新项落新簇第 0 格，终结标记顺延一格。
            None => Ok(Slot::Cluster { clus: c, idx: 0 }),
        }
    }

    /// 根目录区的工作副本：目录项要落在根目录区时才有用（整扇区写回的底稿）；
    /// 目标在子目录里时给一片空的（省一次至多 32KiB 的克隆）。
    fn root_work(&self, parent: DirRef) -> Vec<u8> {
        if parent == DirRef::Root {
            self.root.clone()
        } else {
            Vec::new()
        }
    }

    /// 把一个簇整簇清零落盘（新建目录、给目录接簇——目录簇的内容必须是干净的
    /// 终结标记，不能是上一任文件的残留）。
    fn zero_cluster(&mut self, clus: u32) -> bool {
        let zero = [0u8; SECTOR_SZ];
        let lba = self.clus_lba(clus);
        for s in 0..self.bpb.spc as u64 {
            if !self.write_sector(lba + s, &zero) {
                return false;
            }
        }
        true
    }

    /// 改目录里的一个项并落盘、回读对账：根目录 = 内存镜像 `root2` 改后整扇区写回
    /// （根扇区写回——该段的同扇区邻槽一并带上）；子目录 = 该项所在扇区读改写。
    /// 子目录簇若正在单簇缓存里，缓存同步改——随后的查找不必再读盘。回 false =
    /// 没写成或回读不符（调用方按「盘面可能已变」处理：根镜像只在回读相符时才装）。
    fn dir_patch_entry(
        &mut self,
        slot: Slot,
        root2: &mut [u8],
        f: impl FnOnce(&mut [u8; 32]),
    ) -> bool {
        self.dir_patch(slot, root2, f, true)
    }

    /// [`Self::dir_patch_entry`] 的本体。`record` = 这一次要是「写出去之后回读失败」，
    /// 把这一格记成目录项欠账（补欠账自己重写那一格时不记，免得记反）。
    fn dir_patch(
        &mut self,
        slot: Slot,
        root2: &mut [u8],
        f: impl FnOnce(&mut [u8; 32]),
        record: bool,
    ) -> bool {
        let mut e = [0u8; 32];
        let mut sec = [0u8; SECTOR_SZ];
        let lba;
        let in_off;
        match slot {
            Slot::Root(i) => {
                let o = i * 32 / SECTOR_SZ * SECTOR_SZ;
                e.copy_from_slice(&root2[i * 32..i * 32 + 32]);
                f(&mut e);
                root2[i * 32..i * 32 + 32].copy_from_slice(&e);
                sec.copy_from_slice(&root2[o..o + SECTOR_SZ]);
                lba = self.bpb.hidden as u64 + self.bpb.root_sector as u64 + (i * 32 / SECTOR_SZ) as u64;
                in_off = i * 32 % SECTOR_SZ;
            }
            Slot::Cluster { clus, idx } => {
                in_off = idx * 32 % SECTOR_SZ;
                lba = self.clus_lba(clus) + (idx * 32 / SECTOR_SZ) as u64;
                if !self.read_sector(lba, &mut sec) {
                    return false;
                }
                let mut old = [0u8; 32];
                old.copy_from_slice(&sec[in_off..in_off + 32]);
                e.copy_from_slice(&old);
                f(&mut e);
                sec[in_off..in_off + 32].copy_from_slice(&e);
                if !self.write_sector(lba, &sec) {
                    return false; // 没写出去：盘面没动，干净失败
                }
                let mut back = [0u8; SECTOR_SZ];
                if !self.read_sector(lba, &mut back) || back[in_off..in_off + 32] != e {
                    // 写出去了却核不上（回读失败）：盘上是旧项还是新项不可知——记成欠账。
                    // 不变量：同一格不会有两笔欠账并存。动盘的入口都先经 [`Self::settle_first`]，
                    // 上一笔没补清就不放新的写进来，所以走到这里的格子一定是没有欠账的。
                    // （2026-12-09 浸泡实抓过「两笔失败落在同一格、中间不补」的序列：只留最早
                    // 那一笔，补账时盘上是更新的新项，这笔被当成「已被改走」作废，幻影目录项
                    // 就留在盘上。堵在入口，比在这里合并更靠前。）
                    if record {
                        debug_assert!(
                            self.owed_entries.iter().all(|(s, _, _)| *s != slot),
                            "同一格两笔目录项欠账并存：有动盘入口没先补欠账"
                        );
                        self.owed_entries.push((slot, old, e));
                    }
                    return false;
                }
                // 落盘并回读相符之后，单簇缓存里若正是这一簇：同步改（缓存与盘面在
                // 这一项上保持一致，随后的查找不必再读盘）。
                if self.cache_clus == clus {
                    self.cache[idx * 32..idx * 32 + 32].copy_from_slice(&e);
                }
                return true;
            }
        }
        if !self.write_sector(lba, &sec) {
            return false; // 没写出去：盘面没动，干净失败
        }
        let mut back = [0u8; SECTOR_SZ];
        if !(self.read_sector(lba, &mut back) && back[in_off..in_off + 32] == e) {
            // 写出去了却核不上：记成欠账——补欠账时按根目录内存镜像重写这一扇区。
            if record && !self.owed_root_slots.contains(&slot.root_index()) {
                self.owed_root_slots.push(slot.root_index());
            }
            return false;
        }
        true
    }

    /// 把一条簇链在 `fat2` 上标 Free（文件或目录的；环状与断链被 `max` 轮钉死）。
    fn free_chain(&self, fat2: &mut [u8], first: u32) {
        let bits = self.bpb.fat_bits;
        let max = 2 + self.bpb.cluster_count;
        let mut c = first;
        for _ in 0..max {
            if !(2..max).contains(&c) {
                break;
            }
            let next = fat_entry(fat2, c, bits);
            if fat_set(fat2, c, 0, bits).is_none() {
                break;
            }
            match next {
                Some(FatEntry::Next(v)) => c = v,
                _ => break, // EOC / Free / Bad / 保留值——释放当前簇即止
            }
        }
    }

    /// 把 `fat2` 里改动过的扇区写到双 FAT（FAT1 不读不核——mkfat 双副本同写惯例，
    /// v1 信任面）。2026-12-03 FAT16 起只写改动过的扇区：FAT16 大卷的 FAT 至
    /// 128KiB（256 扇区），整表回写 = 一次存文件 512 次 RPC；逐扇区与镜像比对，
    /// 常态只有 1 到 3 个扇区变了（新链头尾 + 旧链释放段）。比对只看 `fat_sz`
    /// 覆盖的前缀（缓冲余部是 0 填充）。
    ///
    /// **写成不等于作数**（2026-12-09）：这一轮写到盘上的扇区全进 [`Self::owed_sectors`]，
    /// 由装下 `fat2` 的 [`Self::install_fat`] 销账——调用方其后的步骤失败、没装回工作副本，
    /// 它们就留着，下一次落盘（或 [`Self::settle_owed`]）按内存真值写回去。写半途失败
    /// 同理。欠账的簇链（[`Self::owed_chains`]）进来先在 `fat2` 上补放，同样到装回才销。
    /// 回 `false` = 有一次写失败，调用方不装 `fat2`。
    fn write_fat_delta(&mut self, fat2: &mut [u8]) -> bool {
        let owed = self.owed_chains.clone();
        for &first in &owed {
            self.free_chain(fat2, first);
        }
        let fat_base = self.bpb.hidden as u64 + self.bpb.fat_sector as u64;
        let mut ok = true;
        for i in 0..self.bpb.fat_sz as u64 {
            let o = i as usize * SECTOR_SZ;
            let changed = fat2[o..o + SECTOR_SZ] != self.fat[o..o + SECTOR_SZ];
            if !changed && !self.owed_sectors.contains(&i) {
                continue; // 未改动的扇区不重写
            }
            let mut sec = [0u8; SECTOR_SZ];
            sec.copy_from_slice(&fat2[o..o + SECTOR_SZ]);
            for k in 0..self.bpb.nfats as u64 {
                if !self.write_sector(fat_base + k * self.bpb.fat_sz as u64 + i, &sec) {
                    ok = false;
                    break;
                }
            }
            if !self.owed_sectors.contains(&i) {
                self.owed_sectors.push(i);
            }
            if !ok {
                break;
            }
        }
        ok
    }

    /// 一次落盘的全过点：装回工作副本（镜像换新），欠账销清——盘面此刻与它一致。
    fn install_fat(&mut self, fat2: Vec<u8>) {
        self.fat = fat2;
        self.owed_sectors.clear();
        self.owed_chains.clear();
    }

    /// 补落盘欠账（服务循环每次醒来调一次，零欠账时零开销）：放掉欠的簇链、把上一次
    /// 没写完整或写成功却没作数的 FAT 扇区按内存真值重写、把「写出去却核不上」的目录项
    /// 按内存真值写回（根目录槽按镜像重写整扇区；子目录槽盘上仍是失败那次的新项才写回
    /// 旧项）。回 `true` = 有欠账且这一次全部补成；没有欠账回 `false`；写还是失败（盘仍
    /// 不可写 / 会话已毒化）回 `false`，没补成的留着下一次再试。
    pub fn settle_owed(&mut self) -> bool {
        if !self.has_owed() || !self.sess_ok {
            return false;
        }
        let fat_owed = !self.owed_chains.is_empty() || !self.owed_sectors.is_empty();
        if fat_owed {
            let mut fat2 = self.fat.clone();
            if !self.write_fat_delta(&mut fat2) {
                return false;
            }
            self.install_fat(fat2);
            self.free_dirty = true; // 放了链：空闲缓存置脏，下次 STATFS 走盘面复扫
        }
        self.cache_clus = 0;
        self.rewrite_owed_root() && self.restore_owed_entries()
    }

    /// 此刻有没有落盘欠账（FAT 扇区 / 簇链 / 目录项）。
    fn has_owed(&self) -> bool {
        !(self.owed_chains.is_empty()
            && self.owed_sectors.is_empty()
            && self.owed_root_slots.is_empty()
            && self.owed_entries.is_empty())
    }

    /// 动盘之前先把欠账补上；补不成（盘仍不可写 / 读不出 / 会话已毒化）回 `false`，调用方
    /// 拒这一次——不动盘、不吞调用者的事务号。
    ///
    /// 不许在残留之上落新的写（2026-12-09 宿主挂具实抓）。一次删除在「目录项写出去、回读
    /// 失败」上中断之后，盘面那一格已是删除标记、簇链还占着，内存仍认这一项。此刻：
    /// - 往同一个目录里建新项：`dir_alloc_slot` 从盘上读目录，把那一格当空槽占用——被删
    ///   一半的那一项从此没人记得（簇泄漏），客户端先前拿到的「删除失败」成了谎话；
    /// - 对同一个文件做 TRUNC：目录里查不到它，按「无此名新建」落一个全零文件，原内容没了；
    /// - 客户端照原样重试删除：对着删除标记再标一次删、放掉簇链就回成功，随后服务循环补欠账
    ///   把这一项「补」回盘上——指着一串已经放掉的簇；
    /// - 闲置落盘后写者带着原事务号回来续写：读回的底稿是残留之上的样子，文件前半截被零盖掉。
    ///
    /// 读盘都在各自的落盘之前（查目录、读全文件、找空槽），所以守卫设在入口上；`commit` 自己
    /// 的那一道另有来历：服务循环每转一圈是「补欠账 → 到点闲置落盘 → 收下一个请求」，循环
    /// 那一次补不成时，落盘得自己再补。欠账没清就不动盘。
    fn settle_first(&mut self) -> bool {
        if !self.has_owed() {
            return true;
        }
        self.settle_owed();
        !self.has_owed()
    }

    /// 目录项欠账（根目录槽）：按内存镜像重写这些槽所在的扇区并回读；补成的销账，
    /// 没补成的留着。镜像永远是真相（成功的调用方才装回工作副本），所以不存在过期。
    fn rewrite_owed_root(&mut self) -> bool {
        let slots = core::mem::take(&mut self.owed_root_slots);
        let root = core::mem::take(&mut self.root);
        let root_sector = self.bpb.hidden as u64 + self.bpb.root_sector as u64;
        let mut still = Vec::new();
        let mut ok = true;
        for i in slots {
            if !ok {
                still.push(i);
                continue;
            }
            let o = i * 32 / SECTOR_SZ * SECTOR_SZ;
            let lba = root_sector + (i * 32 / SECTOR_SZ) as u64;
            let mut sec = [0u8; SECTOR_SZ];
            sec.copy_from_slice(&root[o..o + SECTOR_SZ]);
            let mut back = [0u8; SECTOR_SZ];
            ok = self.write_sector(lba, &sec) && self.read_sector(lba, &mut back) && back == sec;
            if !ok {
                still.push(i);
            }
        }
        self.root = root;
        self.owed_root_slots = still;
        ok
    }

    /// 目录项欠账（子目录槽）：盘上仍是失败那次写出去的新项，就按内存认的旧项写回；
    /// 盘上不是那个新项（写没落），这笔作废。有一笔补不成（读不出 / 写不进）就停下，
    /// 它和后面的留着。
    fn restore_owed_entries(&mut self) -> bool {
        let owed = core::mem::take(&mut self.owed_entries);
        let mut keep = Vec::new();
        let mut ok = true;
        for (slot, old, new) in owed {
            if !ok {
                keep.push((slot, old, new));
                continue;
            }
            let Slot::Cluster { clus, idx } = slot else {
                continue; // 根目录槽走 rewrite_owed_root
            };
            let lba = self.clus_lba(clus) + (idx * 32 / SECTOR_SZ) as u64;
            let in_off = idx * 32 % SECTOR_SZ;
            let mut sec = [0u8; SECTOR_SZ];
            if !self.read_sector(lba, &mut sec) {
                keep.push((slot, old, new));
                ok = false;
                continue;
            }
            if sec[in_off..in_off + 32] != new {
                continue; // 盘上不是那个新项 = 那一次写没落（盘上仍是旧项）：这笔作废
            }
            let mut none: [u8; 0] = [];
            if !self.dir_patch(slot, &mut none, |e| *e = old, false) {
                keep.push((slot, old, new));
                ok = false;
            }
        }
        self.owed_entries = keep;
        ok
    }

    /// 新建子目录的首簇落盘：整簇清零，头两项 `.`（指本簇）与 `..`（指父目录的
    /// 首簇；父是根目录写 0）。
    fn write_new_dir_cluster(&mut self, clus: u32, parent_clus: u32) -> bool {
        let csz = self.cluster_sz();
        let mut clus_buf = vec![0u8; csz];
        if init_dir_cluster(&mut clus_buf, clus, parent_clus, self.bpb.fat_bits).is_none() {
            return false;
        }
        let lba = self.clus_lba(clus);
        for s in 0..self.bpb.spc as usize {
            let mut sec = [0u8; SECTOR_SZ];
            sec.copy_from_slice(&clus_buf[s * SECTOR_SZ..(s + 1) * SECTOR_SZ]);
            if !self.write_sector(lba + s as u64, &sec) {
                return false;
            }
        }
        self.cache_clus = 0;
        true
    }

    /// 子目录是不是空目录（除 `.` / `..` 没有活动项）。首簇 0 = 空目录。
    /// `Err(ST_BAD)` = 走查读不出来（会话毒化 / 链断 / RPC 读失败）——这与「不空」是
    /// 两回事：调用方回 `ST_BAD`，别让客户端去找根本不存在的隐藏项（2026-12-09 宿主
    /// 挂具实抓：此前读不出来一律按不空处理）。
    fn dir_is_empty(&mut self, first: u32) -> Result<bool, u8> {
        if first == 0 {
            return Ok(true);
        }
        let Some(clusters) = self.dir_clusters(DirRef::Chain(first)) else {
            return Err(ST_BAD);
        };
        let csz = self.cluster_sz();
        for c in clusters {
            if !self.load_clus(c) {
                return Err(ST_BAD);
            }
            if !dir_cluster_is_empty(&self.cache[..csz]) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // ---- 写事务的入口 ----

    /// 写目标所在的目录：根目录文件 = 根；子目录文件 = 父目录的簇链（此刻重新走查
    /// ——落盘时目录可能已经不在了）。父目录不是盘上的 FAT 目录 → None。
    /// - `Ok(Some(..))`：父目录；
    /// - `Ok(None)`：这条路径不归 FAT 层（非 8.3 段 / 父目录不是盘上的目录）；
    /// - `Err(ST_BAD)`：父目录在不在盘上**不可知**（走查读不出来：RPC 失败 / 链断 /
    ///   会话毒化）。这不是「不归 FAT 层」——调用方回 `ST_BAD`，不许把它交回 RAM 树
    ///   冒充成功（PUT / TRUNC / MKDIR 会落进 RAM、重启即失；UNLINK 会被报成「没有」），
    ///   也不许当成「目录已不在」（2026-12-09 宿主挂具实抓）。
    fn target_dir(&mut self, key: &TxnKey) -> Result<Option<DirRef>, u8> {
        if key.depth() == 1 {
            return Ok(Some(DirRef::Root));
        }
        let wire = key_wire_parent(key);
        match self.resolve(&wire) {
            FatPath::Dir(d) if d.first_clus >= 2 => Ok(Some(DirRef::Chain(d.first_clus))),
            FatPath::Bad => Err(ST_BAD),
            _ => Ok(None),
        }
    }

    /// 盘上同名目录作文件写目标 = 类型冲突（ST_BAD）；`Err` = 走查坏。
    fn same_name_dir(&mut self, parent: DirRef, n11: &[u8; 11]) -> Result<bool, u8> {
        match self.dir_lookup(parent, n11) {
            Ok(Some((_, DirKind::Dir(_)))) => Ok(true),
            Ok(_) => Ok(false),
            Err(st) => Err(st),
        }
    }

    /// FAT 路径 PUT 分片入暂存槽。None = 这条路径不归 FAT 层（非全大写 8.3 路径，
    /// 或多段路径的父目录不是盘上的 FAT 目录——调用方回落 RAM 通道 `do_put`）；
    /// `Some((结果, 这次写之后调用者攥着的事务号))`。
    ///
    /// `held` = 调用者手里攥着的事务号（0 = 没有）；`proc` = 随行的写者
    /// Process 句柄（本函数接管：开新事务时留在槽里当主人，其余路径关掉）。
    /// 一次只许一个写事务，按 [`decide`] 分派：
    /// - 槽空、调用者没攥事务 → 开新事务（空白底稿）；
    /// - 槽空、调用者攥着事务号（它的事务被闲置落盘、或被回收）→ 读回续写、换发
    ///   新事务号；盘上已被别的写者重写 → [`ST_CONFLICT`]（闲置落盘刀）；
    /// - 主人（`held` 等于槽的事务号）同目标 → 续写；异目标 → 旧槽先落盘再开
    ///   新事务（旧语义的「跨名写先自动 commit 旧槽」；调用者攥着事务，新事务的
    ///   底稿取盘上现内容）；
    /// - 外人、主人活着 → [`ST_BUSY`]（客户端退避重试；目标不归 FAT 层的照旧回 `None`）；
    ///   主人已死 → 残留落盘回收，再开新事务。
    ///
    /// 续写（同目标）不再走目录：每片 192 字节的 PUT 不付目录 I/O。
    pub fn stage_put(
        &mut self,
        path: &[u8],
        off: u32,
        data: &[u8],
        held: u32,
        proc: Handle,
    ) -> Option<(StageRes, u32)> {
        let key = txn_key_of(path)?;
        let end = off as usize + data.len(); // u32 + ≤CHUNK：64 位下无溢出
        // 尺寸帽先于一切槽操作（不触碰既有暂存——拒绝语义干净）。
        if end > FILE_SIZE_MAX {
            if proc != 0 {
                let _ = berry_handle_close(proc);
            }
            return Some((StageRes::Deny(ST_FULL), self.txn_now(held)));
        }
        // 盘上有上一次失败留下的残留、这会儿补不上：不落新的写（见 [`Self::settle_first`]）。
        if !self.settle_first() {
            if proc != 0 {
                let _ = berry_handle_close(proc);
            }
            return Some((StageRes::Deny(ST_BAD), self.txn_now(held)));
        }
        // 根目录里的同名目录：内存镜像一查即知，各路都先拒（续写也拒——续写的
        // 事务开在同名文件上，盘上那项目前不可能是目录；真撞上就是盘面坏了）。
        if key.depth() == 1 && matches!(self.find_root(&key.last()), Some(DirKind::Dir(_))) {
            if proc != 0 {
                let _ = berry_handle_close(proc);
            }
            return Some((StageRes::Deny(ST_BAD), self.txn_now(held)));
        }
        let mut proc = proc;
        let act = decide(self.slot_view(), self.owner_alive(), held, key.as_bytes());
        // 新开事务的三条路共用的开门动作：定目录（父目录不是盘上目录 = 这条路径
        // 不归 FAT 层，槽空、无副作用，回 None 让 RAM 树接）、拒同名目录、底稿。
        // 没开成槽的每一种都是「开槽之前的拒面」：应答里的事务号原样回调用者带来的
        // `held`（见 [`held_now`]）——回 0 等于替它清掉事务号，闲置落过盘的写者回头再写
        // 同一个文件就成了从零重写（2026-12-09 宿主挂具实抓）。
        let mut open = |f: &mut Self, parent: DirRef, on_disk: bool| -> Option<(StageRes, u32)> {
            match f.same_name_dir(parent, &key.last()) {
                Ok(true) => Some((StageRes::Deny(ST_BAD), held)),
                Ok(false) => {
                    let r = if on_disk {
                        f.open_txn_on_disk(&key, parent, off, data, end, proc)
                    } else {
                        Ok(f.open_txn(key, parent, off, data, end, proc))
                    };
                    Some(match r {
                        Ok(x) => {
                            proc = 0;
                            (StageRes::Staged, x)
                        }
                        Err(st) => (StageRes::Deny(st), held),
                    })
                }
                Err(st) => Some((StageRes::Deny(st), held)),
            }
        };
        let out = match act {
            WAct::Continue => {
                let s = self.staging.as_mut().unwrap();
                if end > s.buf.len() {
                    grow_zero(&mut s.buf, end); // off 超现长 = 零填充扩容（PUT 语义）
                }
                s.buf[off as usize..end].copy_from_slice(data);
                s.touch_ns = now();
                s.flush_fail = 0;
                (StageRes::Staged, s.xid)
            }
            WAct::Busy => match self.target_dir(&key) {
                // 这条路径不归 FAT 层：不看槽的脸色，交回 RAM 通道——槽空时同一条调用
                // 也是回 None，写者的结果不该取决于暂存槽里有没有别人的事务。
                Ok(None) => return None,
                // 归 FAT 层，或走查读不出来（不可知 ≠ 不归 FAT 层，见 [`Self::target_dir`]）：
                // 回忙。走查失败不改回 ST_BAD——槽确实忙着，这就是 FAT 层对这条路径的答案。
                _ => {
                    self.note_busy(&key);
                    (StageRes::Deny(ST_BUSY), 0)
                }
            },
            WAct::New => match self.target_dir(&key) {
                Ok(Some(parent)) => open(self, parent, false)?,
                Ok(None) => return None,
                // 开槽之前的拒面：不碰调用者的事务号（见 [`held_now`]）。
                Err(_) => (StageRes::Deny(ST_BAD), self.txn_now(held)),
            },
            WAct::Resume => match self.target_dir(&key) {
                Ok(Some(parent)) => {
                    if self.resume_conflict(held, &key) {
                        (StageRes::Deny(ST_CONFLICT), 0)
                    } else {
                        open(self, parent, true)?
                    }
                }
                Ok(None) => return None,
                Err(_) => (StageRes::Deny(ST_BAD), self.txn_now(held)),
            },
            WAct::Switch | WAct::Reclaim => {
                if matches!(act, WAct::Reclaim) {
                    self.note_reclaim();
                }
                let old = self.staging.as_ref().map(|s| (s.xid, s.key));
                match self.flush_old() {
                    // 落盘失败 = 旧槽保留、新写拒；主人仍攥着旧事务，外人什么都
                    // 不攥。
                    Some(st) => (StageRes::Deny(st), if matches!(act, WAct::Switch) { held } else { 0 }),
                    None => {
                        if matches!(act, WAct::Reclaim) {
                            // 被回收的「死主人」可能其实活着（主人不明的事务过了租期
                            // 就被当死）：记一笔，它带着旧事务号回来时照样判撞车。
                            self.note_flushed(old);
                        }
                        // 调用者攥着事务号：它写到一半换了个文件（主人换目标），新事务的
                        // 底稿取盘上现内容——不然回头再写前一个文件时，前半截被零盖掉；
                        // 它攥着的若是自己被落过盘的事务而目标文件已被重写，照样撞车。
                        let keep = if matches!(act, WAct::Switch) { held } else { 0 };
                        // 换目标没换成（应答里的事务号原样是主人带来的那个）：旧事务这一轮
                        // 已经替主人落了盘，它日后带着这个号回头续写**旧目标**，走的也是
                        // 续写路——照闲置落盘那一条路（[`Self::idle_flush`]）记一笔，旧目标
                        // 期间被别人重写过照样判撞车。换成了的不记：应答里是新的号。
                        let mut kept_old = false;
                        let out = if held != 0 && self.resume_conflict(held, &key) {
                            (StageRes::Deny(ST_CONFLICT), keep)
                        } else {
                            match self.target_dir(&key) {
                                Ok(Some(parent)) => {
                                    let r = open(self, parent, held != 0)?;
                                    kept_old = !matches!(r, (StageRes::Staged, _));
                                    r
                                }
                                // 新目标不归 FAT 层：旧槽同样已经落了盘，RAM 通道接手。
                                Ok(None) => {
                                    if matches!(act, WAct::Switch) {
                                        self.note_flushed(old);
                                    }
                                    return None;
                                }
                                Err(_) => {
                                    kept_old = true;
                                    (StageRes::Deny(ST_BAD), keep)
                                }
                            }
                        };
                        if kept_old && matches!(act, WAct::Switch) {
                            self.note_flushed(old);
                        }
                        out
                    }
                }
            }
        };
        if proc != 0 {
            let _ = berry_handle_close(proc);
        }
        Some(out)
    }

    /// FAT 路径 TRUNC = commit 触发点。None = 这条路径不归 FAT 层（RAM 通道
    /// `do_trunc`）。入参同 [`Self::stage_put`]：只有返回 `Some(..)` 时才接管并关闭
    /// `proc`（返回 `None` 时不动 `proc`，交由调用方统一关闭——此前在 `target_dir()?`
    /// 之前提前关闭，走 `None` 时导致 `main.rs` double-close，2026-12-08 实抓）；
    /// `Some((状态码, 这次写之后调用者攥着的事务号))`。
    /// - 槽空 → 盘上现内容（或空内容）截断后落盘（`stage_trunc_fresh`）；调用者
    ///   攥着事务号而盘上那个文件已被别的写者重写 → [`ST_CONFLICT`]（闲置落盘刀：
    ///   不然这次关闭会把别人重写的文件截到它写到一半的长度）；
    /// - 主人同目标 → 暂存内容按 size 截断后落盘、槽清空；
    /// - 主人换目标 → 旧槽先落盘，再对目标做 fresh 截断；
    /// - 外人、主人活着 → [`ST_BUSY`]；主人已死 → 残留落盘回收后做 fresh
    ///   截断。
    ///
    /// 哪一条路都一样：目标不归 FAT 层就回 `None`，不看暂存槽的脸色。
    pub fn stage_trunc(&mut self, path: &[u8], size: u32, held: u32, proc: Handle) -> Option<(u8, u32)> {
        let key = txn_key_of(path)?;
        if key.depth() == 1 && matches!(self.find_root(&key.last()), Some(DirKind::Dir(_))) {
            if proc != 0 {
                let _ = berry_handle_close(proc);
            }
            return Some((ST_BAD, self.txn_now(held))); // 根目录里的同名目录——文件写目标类型冲突
        }
        let size = size as usize;
        if size > FILE_SIZE_MAX {
            if proc != 0 {
                let _ = berry_handle_close(proc);
            }
            return Some((ST_FULL, self.txn_now(held)));
        }
        // 盘上有残留、补不上：不落新的写（见 [`Self::settle_first`]）。
        if !self.settle_first() {
            if proc != 0 {
                let _ = berry_handle_close(proc);
            }
            return Some((ST_BAD, self.txn_now(held)));
        }
        let act = decide(self.slot_view(), self.owner_alive(), held, key.as_bytes());
        let out = match act {
            WAct::New => match self.target_dir(&key) {
                Ok(Some(parent)) => self.trunc_fresh_after_dir(&key, parent, size, held),
                Ok(None) => return None,
                Err(_) => (ST_BAD, self.txn_now(held)), // 读不出来 ≠ 不归 FAT 层；事务号不吞
            },
            WAct::Resume => match self.target_dir(&key) {
                Ok(Some(parent)) => {
                    if self.resume_conflict(held, &key) {
                        (ST_CONFLICT, 0)
                    } else {
                        self.trunc_fresh_after_dir(&key, parent, size, held)
                    }
                }
                Ok(None) => return None,
                Err(_) => (ST_BAD, self.txn_now(held)),
            },
            WAct::Continue => {
                let old = self.staging.take().unwrap();
                let mut buf = old.buf;
                if size > buf.len() {
                    grow_zero(&mut buf, size); // 零扩（TRUNC 语义，do_trunc 同形）
                } else {
                    buf.truncate(size); // 截断
                }
                let st = self.commit(&old.key, &buf);
                if st != berry_fsproto::ST_OK {
                    // 落盘失败槽保留
                    self.staging = Some(Staged {
                        key: old.key,
                        parent: old.parent,
                        buf,
                        xid: old.xid,
                        proc: old.proc,
                        touch_ns: old.touch_ns,
                        flush_fail: old.flush_fail,
                    });
                    (st, old.xid)
                } else {
                    if old.proc != 0 {
                        let _ = berry_handle_close(old.proc);
                    }
                    (st, 0)
                }
            }
            WAct::Switch | WAct::Reclaim => {
                if matches!(act, WAct::Reclaim) {
                    self.note_reclaim();
                }
                let old = self.staging.as_ref().map(|s| (s.xid, s.key));
                match self.flush_old() {
                    Some(st) => (st, if matches!(act, WAct::Switch) { held } else { 0 }),
                    None => {
                        if matches!(act, WAct::Reclaim) {
                            // 被回收的「死主人」可能其实活着：记一笔，它带着旧事务号回来时
                            // 照样判撞车（同 stage_put）。
                            self.note_flushed(old);
                        }
                        match self.target_dir(&key) {
                            Ok(Some(parent)) => {
                                (self.trunc_switch_after_dir(&key, parent, size, held), 0)
                            }
                            // 目标不归 FAT 层：旧槽已经替主人落了盘，这条交回 RAM 通道——槽空时
                            // 同一条调用也是回 None。应答里的事务号原样是主人带来的（调用方走
                            // `txn_now(held)`）：照 stage_put 的换目标分支记一笔，主人带着旧事务号
                            // 回头续写旧目标时判得出撞车。
                            Ok(None) => {
                                if matches!(act, WAct::Switch) {
                                    self.note_flushed(old);
                                }
                                return None;
                            }
                            // 走查读不出来 ≠ 目标不归 FAT 层（见 [`Self::target_dir`]）。
                            Err(_) => (ST_BAD, 0),
                        }
                    }
                }
            }
            WAct::Busy => match self.target_dir(&key) {
                // 不归 FAT 层：交回 RAM 通道，不看槽的脸色（同 stage_put）。
                Ok(None) => return None,
                _ => {
                    self.note_busy(&key);
                    (ST_BUSY, 0)
                }
            },
        };
        if proc != 0 {
            let _ = berry_handle_close(proc);
        }
        Some(out)
    }

    /// 主人换目标 / 死主人的残留被回收之后的 fresh 截断（目标目录此刻已定）。调用者攥着
    /// 事务号而目标已被重写的照旧判撞车。
    fn trunc_switch_after_dir(
        &mut self,
        key: &TxnKey,
        parent: DirRef,
        size: usize,
        held: u32,
    ) -> u8 {
        if held != 0 && self.resume_conflict(held, key) {
            return ST_CONFLICT;
        }
        // 旧槽刚落定，调用者攥着的事务号已经交账：这一段按「手里没有事务」走，只看状态码。
        self.trunc_fresh_after_dir(key, parent, size, 0).0
    }

    /// TRUNC 定到父目录之后的那一段（续开 / 续写 / 换目标后的 fresh 截断共用）：查同名目录、
    /// fresh 截断。没落定的每一种都是「开槽之前的拒面」——应答里的事务号原样回调用者带来的
    /// `held`（见 [`held_now`]）：回 0 等于替它清掉事务号，闲置落过盘的写者回头再写同一个
    /// 文件就成了从零重写、前半截被零盖掉（2026-12-09 宿主挂具实抓）。落定了才清零。
    fn trunc_fresh_after_dir(&mut self, key: &TxnKey, parent: DirRef, size: usize, held: u32) -> (u8, u32) {
        match self.same_name_dir(parent, &key.last()) {
            Ok(true) => (ST_BAD, self.txn_now(held)),
            Ok(false) => {
                let st = self.stage_trunc_fresh(key, parent, size);
                (st, if st == ST_OK { 0 } else { self.txn_now(held) })
            }
            Err(st) => (st, self.txn_now(held)),
        }
    }

    /// 未 staged 目标的 TRUNC：盘上现文件读全 → 截断 → 落盘；盘上无此名 =
    /// 空内容落盘（建空文件）。盘上内容读不出（链断/RPC 失败）= 诚实拒
    /// ST_BAD——内容不可知时不盲写。
    fn stage_trunc_fresh(&mut self, key: &TxnKey, parent: DirRef, size: usize) -> u8 {
        let mut buf = Vec::new();
        match self.dir_lookup(parent, &key.last()) {
            Ok(Some((_, DirKind::File(f)))) => {
                // 盘上目录项 size 帽（handle_get 同款守卫）：野值直读全量 =
                // Vec::with_capacity(f.size) 巨分配——berry-libc 静态堆耗尽
                // malloc null → abort 杀常驻服务。A-5 materialize 原有此帽，
                // A-6 换轨时丢了（对抗审查实抓回归）。
                if f.size as usize > FILE_SIZE_MAX {
                    return ST_FULL;
                }
                match self.read_all(&f) {
                    Some(mut d) => {
                        if size > d.len() {
                            grow_zero(&mut d, size);
                        } else {
                            d.truncate(size);
                        }
                        buf = d;
                    }
                    None => {
                        return ST_BAD;
                    }
                }
            }
            Ok(Some(_)) => return ST_BAD, // 同名目录——类型冲突
            Ok(None) => {
                // 盘上无此名：按 TRUNC create-or-resize 语义（与 RAM 树 Tree::trunc 同律）
                // 零扩到 size 字节；size == 0 仍零分配落空文件（2026-12-08 随机模型测实抓：
                // 此前忽略 size > 0、一律落 0 字节空文件）。
                if size > 0 {
                    grow_zero(&mut buf, size);
                }
            }
            Err(st) => return st,
        }
        self.commit(key, &buf)
    }

    /// staging 落盘（commit 点；序与 crash 窗口见模块头）。目标 `key` 所在的目录
    /// 此刻重新走查（目录已不在 = ST_NOENT：槽由调用方处置）。工作副本
    /// fat2/root2 全程不改 self——任一步失败内存态零变化（client 重 PUT 重试
    /// 路径成立）。返回 ST_OK / ST_FULL（数据簇·目录满）/ ST_BAD。
    fn commit(&mut self, key: &TxnKey, data: &[u8]) -> u8 {
        // 毒化早退先行：零状态触碰——STATFS 冻结真值仍可服务（对抗审查
        // 实抓：置脏先于守卫会把「什么都没写」也标记过期，毒化后一次写
        // 尝试即令 df 永久 ST_BAD，打破 statfs 文档契约）。
        if !self.sess_ok {
            return ST_BAD;
        }
        if !self.settle_first() {
            return ST_BAD; // 残留没补上：不在它上面落盘（闲置落盘的重试也走这里）
        }
        // C-2 刀 2：FAT 写路径——STATFS 空闲缓存失效（守卫后、首写前置
        // 脏：半途失败的孤儿链只在盘面，重读比信任镜像诚实；空置一次的
        // 代价 = 下次 STATFS 多 fat_sz 次 RPC，可忽略）。
        self.free_dirty = true;
        let parent = match self.target_dir(key) {
            Ok(Some(p)) => p,
            Ok(None) => return ST_NOENT,
            // 父目录在不在不可知：按失败留着槽重试，不当成「目录已不在」。
            Err(_) => return ST_BAD,
        };
        let n11 = key.last();
        let csz = self.cluster_sz();
        let nclus = if data.is_empty() {
            0 // 空文件 first=0 无链（mkfat 空文件占簇惯例不采用——两端都解析）
        } else {
            (data.len() + csz - 1) / csz
        };
        let max = 2 + self.bpb.cluster_count;
        let bits = self.bpb.fat_bits;
        let mut fat2 = self.fat.clone();
        let mut root2 = self.root_work(parent);
        // ⓪ 目录槽前置选定（2026-12-03 起先于数据落盘——根满/目录满直接 ST_FULL，不白写
        // 数据簇与 FAT、不留孤儿链）：同名覆写 → 目录里的空槽 → 无槽 = ST_FULL。
        // 子目录里的新文件若赶上目录末簇只剩最后一项，这里先给目录接一个清零簇。
        let found = self.dir_lookup(parent, &n11);
        let (slot, old_first) = match found {
            Ok(Some((slot, DirKind::File(f)))) => (slot, f.first_clus),
            Ok(Some(_)) => return ST_BAD, // 同名目录——类型冲突
            Ok(None) => match self.dir_alloc_slot(parent, &mut fat2) {
                Ok(slot) => (slot, 0),
                Err(st) => return st,
            },
            Err(st) => return st,
        };
        // ① 旧链 collect（覆写面；新建/空文件无链。环状 FAT 被 max 轮钉死，
        // 重复项释放幂等无害）。
        let mut old_chain: Vec<u32> = Vec::new();
        // 首簇越域（盘面目录项畸形——`dir_entry` 不知簇数）= 没有可释放的旧链：不收
        // （与 `free_chain` 的越域即止同口径）。此前照收进 old_chain，④ 的 `fat_set`
        // 对它回 None——数据扇区（③）写完之后才 ST_BAD，覆写/截短这个文件永远失败；
        // FAT 尾有富余字节时则把 0 写进富余里。2026-12-08 畸形盘面巡检。
        if (2..max).contains(&old_first) {
            let mut c = old_first;
            for _ in 0..max {
                old_chain.push(c);
                match fat_entry(&self.fat, c, bits) {
                    Some(FatEntry::Next(v)) if (2..max).contains(&v) => c = v,
                    _ => break, // EOC 链尾（正常）/Free/Bad/畸形——collect 止
                }
            }
        }
        // ② 新链分配（旧链标记未释放 → 不重用旧簇；每簇先标 EOC 占位再回填
        // prev 链接；find 从 last+1 续扫 = 簇号升序确定性）。
        let mut chain: Vec<u32> = Vec::with_capacity(nclus);
        for _ in 0..nclus {
            let from = chain.last().map(|&c| c + 1).unwrap_or(2);
            let c = match find_free_cluster(&fat2, from, self.bpb.cluster_count, bits) {
                Some(c) => c,
                None => return ST_FULL, // 数据簇耗尽——内存态未动
            };
            if fat_set(&mut fat2, c, fat_eoc(bits), bits).is_none() {
                return ST_BAD; // 域内簇号必在 FAT 表内——内部不变量破
            }
            if let Some(&prev) = chain.last() {
                if fat_set(&mut fat2, prev, c, bits).is_none() {
                    return ST_BAD;
                }
            }
            chain.push(c);
        }
        // ③ 数据扇区落盘（簇尾零填；空文件零簇零写）。
        for (i, &c) in chain.iter().enumerate() {
            let lba = self.clus_lba(c);
            for s in 0..self.bpb.spc as u64 {
                let src = i * csz + s as usize * SECTOR_SZ;
                let mut sec = [0u8; SECTOR_SZ];
                let take = data.len().saturating_sub(src).min(SECTOR_SZ);
                // take==0 = src 已越过数据尾（尾簇零填扇区）——零长切片也
                // 要求 start ≤ len，跳过拷贝（sec 预零）。
                if take > 0 {
                    sec[..take].copy_from_slice(&data[src..src + take]);
                }
                if !self.write_sector(lba + s, &sec) {
                    return ST_BAD;
                }
            }
            self.cache_clus = 0;
        }
        // ④ 旧链释放（新链已占且数据已落——旧簇此后可再分配）。撕裂恢复
        // 面（B4）：「FAT 已写、根未写」窗的旧首簇在盘面 FAT 已是 Free，
        // ② 升序分配会把它复用进新链——此时再无条件释放 = 打掉新链头
        // （毒环：根指 first、FAT[first]=Free，读文件首簇成功（nth_clus
        // n=0 不验 FAT）后续簇 Bad，且每次重试 commit 重演同环）。∈ 新链
        // 的簇跳过释放（归属已转新链）。正常路径 old_chain ∩ chain = ∅
        // 构造性成立（② 只配 Free 簇、旧链此刻仍标记）——本守卫零行为漂移。
        for &c in &old_chain {
            if chain.contains(&c) {
                continue;
            }
            if fat_set(&mut fat2, c, 0, bits).is_none() {
                return ST_BAD;
            }
        }
        // ⑤ 双 FAT 落盘。
        if !self.write_fat_delta(&mut fat2) {
            return ST_BAD;
        }
        // ⑥ 目录项编码与落盘（槽已在 ⓪ 前定）。
        let first = chain.first().copied().unwrap_or(0);
        let mut e32 = [0u8; 32];
        if encode_file_entry(&n11, first, data.len() as u32, &mut e32, bits).is_none() {
            trap(); // first 域内簇号 + 尺寸帽已检——内部不变量破，不静默
        }
        if !self.dir_patch_entry(slot, &mut root2, |e| *e = e32) {
            return ST_BAD;
        }
        // ⑦ 全过——安装内存态（此刻起读面见新文件；簇缓存失效——簇内容
        // 已变）。staging 槽的处置归调用方（commit 不知调用语境）。
        self.install_fat(fat2);
        if parent == DirRef::Root {
            self.root = root2;
        }
        self.cache_clus = 0;
        // 提交序号（闲置落盘刀）：这个文件从这一刻起是「第 commit_seq 次落盘」的那
        // 一版——落过盘的事务回来续写时对得上号才续。
        self.record_seq(key, match slot {
            Slot::Root(i) => Some(i),
            Slot::Cluster { .. } => None,
        });
        berry_fsproto::ST_OK
    }

    /// 盘上文件的删除，或空目录的删除（2026-12-03 起含子目录里的项）：目录项标
    /// `0xE5` **先落盘**，再把链上各簇在 FAT 里标 Free **后落盘**——次序保证
    /// 崩溃安全：中途掉电最坏是簇泄漏（项已不可见、链没人指），绝不会出现
    /// 「目录项还指着已被判空闲的簇」。回 `Some(状态码)`；这条路径不归 FAT 层
    /// （非全大写 8.3 路径，或父目录不是盘上目录）回 `None`。
    /// 目标是文件而槽里正有它的写事务（**包括盘上还没有、只在槽里的新建文件**——
    /// LIST / GET / STAT 都看得见它，删除不回「没有」）：主人活着回 [`ST_BUSY`]（客户端
    /// 退避重试，闲置半秒后事务自会落盘让位）；主人已死 / 不明的过期了（或主人自己
    /// 来删）先替它落盘并记进 `flushed` 再删
    /// （过租期但仍活着的写者回头续写时会因提交序号对不上而命中 [`ST_CONFLICT`]）。
    /// 目标是目录：空目录才删，非空回 [`ST_NOEMPTY`]。
    pub fn unlink(&mut self, path: &[u8], held: u32) -> Option<u8> {
        let key = txn_key_of(path)?;
        if !self.sess_ok || !self.settle_first() {
            return Some(ST_BAD);
        }
        let parent = match self.target_dir(&key) {
            Ok(Some(p)) => p,
            Ok(None) => return None,
            Err(_) => return Some(ST_BAD),
        };
        let n11 = key.last();
        // 槽里若有同目标写事务：主人活着就回忙；主人死了/不明的过期了（或主人自己来删）
        // 先替它落盘并留档。这一段要在查目录**之前**：① 正在建的新文件只在槽里，先查
        // 会回「没有」；② 落盘会改写目录项的首簇——先查后落盘，手里攥着的旧首簇释放的
        // 是早已释放的旧链，刚落盘的新链就漏了（2026-12-08 宿主挂具实抓两处）。
        if let Some(s) = self.staging.as_ref() {
            if s.key == key {
                if self.owner_alive() && held != s.xid {
                    self.note_busy(&key);
                    return Some(ST_BUSY);
                }
                let old = (s.xid, s.key);
                if let Some(st) = self.flush_old() {
                    return Some(st);
                }
                let seq = self.file_seq(&old.1).unwrap_or(0);
                self.flushed.record(old.0, old.1, seq);
            } else if s.key.as_bytes().len() > key.as_bytes().len()
                && s.key.as_bytes().starts_with(key.as_bytes())
            {
                // 槽里正有这个目录子树下的未落盘写事务（TxnKey 每段定长 11 字节，
                // 字节前缀即精确的祖先目录关系）：该目录不是空目录。若此时按盘面删
                // 目录，槽里的事务提交永远找不到父目录（ST_NOENT）、flush_old 与
                // stage_trunc 又把失败的槽原样放回，整套 FAT 写槽永久楔死
                // （2026-12-08 storage-fs 车道实抓）。
                return Some(ST_NOEMPTY);
            }
        }
        let (slot, kind) = match self.dir_lookup(parent, &n11) {
            Ok(Some(x)) => x,
            Ok(None) => return Some(ST_NOENT),
            Err(st) => return Some(st),
        };
        let first = match kind {
            DirKind::File(f) => f.first_clus,
            DirKind::Dir(d) => {
                match self.dir_is_empty(d.first_clus) {
                    Ok(true) => d.first_clus,
                    Ok(false) => return Some(ST_NOEMPTY),
                    Err(_) => return Some(ST_BAD), // 读不出来 ≠ 不空
                }
            }
            // dir_lookup 只回文件项与目录项（终结项处即停、跳过项不命中）——到不了这里。
            DirKind::End | DirKind::Skip => return Some(ST_BAD),
        };
        Some(self.remove_entry(slot, &key, first))
    }

    /// 建目录（2026-12-03 起落到盘上——此前 MKDIR 只进 RAM 覆盖层，重启即失）。
    /// 只收全大写 8.3 路径：根目录下建 `WORK`，或在盘上已有的 FAT 目录里建子目录
    /// （父目录不是盘上目录 → None，调用方照旧走 RAM 树）。回 `Some(状态码)`：
    /// 同名已在（文件或目录，或槽里正有这条路径的写事务）= ST_EXISTS；目录簇或
    /// 父目录的槽分不出来 = ST_FULL；盘面写失败 = ST_BAD（镜像零变化，空闲簇缓存
    /// 照旧置脏——半途失败的孤儿簇只在盘面）。
    ///
    /// 落盘次序（崩溃安全）：新目录自己的首簇先落盘（`.` 指自己、`..` 指父目录的
    /// 首簇，其余清零——干净的终结标记）→ 双 FAT（新目录簇标链尾；父目录若要接
    /// 新簇也在这里落）→ 父目录里写目录项并回读。中途掉电最坏是一截没人指的
    /// 零簇，父目录里没有这一项——不会出现「父目录指着半截目录」。
    pub fn mkdir(&mut self, path: &[u8]) -> Option<u8> {
        let key = txn_key_of(path)?;
        if !self.sess_ok || !self.settle_first() {
            return Some(ST_BAD);
        }
        let parent = match self.target_dir(&key) {
            Ok(Some(p)) => p,
            Ok(None) => return None,
            Err(_) => return Some(ST_BAD),
        };
        if self.staging.as_ref().is_some_and(|s| s.key == key) {
            return Some(ST_EXISTS); // 槽里正有这条路径的写事务（盘上还没有它）——名字已占
        }
        let n11 = key.last();
        match self.dir_lookup(parent, &n11) {
            Ok(Some(_)) => return Some(ST_EXISTS),
            Err(st) => return Some(st),
            Ok(None) => {}
        }
        let bits = self.bpb.fat_bits;
        let mut fat2 = self.fat.clone();
        let mut root2 = self.root_work(parent);
        // ① 目录自己的簇（链尾标记占位），首簇内容落盘。
        let Some(clus) = find_free_cluster(&fat2, 2, self.bpb.cluster_count, bits) else {
            return Some(ST_FULL);
        };
        if fat_set(&mut fat2, clus, fat_eoc(bits), bits).is_none() {
            return Some(ST_BAD);
        }
        let parent_first = match parent {
            DirRef::Root => 0,
            DirRef::Chain(c) => c,
        };
        // STATFS 空闲缓存置脏（同 commit，守卫后、首写前）：半途失败时孤儿簇
        // 只在盘面，重读比信任镜像诚实。
        self.free_dirty = true;
        if !self.write_new_dir_cluster(clus, parent_first) {
            return Some(ST_BAD);
        }
        // ② 父目录里的槽（父目录若只剩末簇最后一项，这里先给它接一个清零簇）。
        let slot = match self.dir_alloc_slot(parent, &mut fat2) {
            Ok(slot) => slot,
            Err(st) => return Some(st),
        };
        // ③ 双 FAT，再写父目录项并回读。
        if !self.write_fat_delta(&mut fat2) {
            return Some(ST_BAD);
        }
        let e = {
            let mut e32 = [0u8; 32];
            if encode_dir_entry(&n11, clus, &mut e32, bits).is_none() {
                return Some(ST_BAD);
            }
            e32
        };
        if !self.dir_patch_entry(slot, &mut root2, |dst| *dst = e) {
            return Some(ST_BAD);
        }
        // ④ 全过——安装内存态。
        if parent == DirRef::Root {
            self.root = root2;
        }
        self.install_fat(fat2);
        self.cache_clus = 0;
        Some(ST_OK)
    }

    /// [`Self::unlink`] 的盘面段：① 目录项标 `0xE5` 落盘并回读 → ② 链上各簇在
    /// FAT 标 Free、改动扇区落盘（双 FAT）。
    fn remove_entry(&mut self, slot: Slot, key: &TxnKey, first: u32) -> u8 {
        let mut root2 = if matches!(slot, Slot::Root(_)) {
            self.root.clone()
        } else {
            Vec::new()
        };
        // ① 目录项标删除并落盘（此后这一项在盘面已不可见）。
        if !self.dir_patch_entry(slot, &mut root2, |e| e[0] = 0xE5) {
            return ST_BAD;
        }
        // 根目录：内存镜像必须跟上盘面（其后各步成败都一样装——项在盘面已不可见，
        // 内存还列着它 = 读面去走一条可能已释放的链）。子目录没有镜像（每次走盘），
        // 单簇缓存里的那一项已由 dir_patch_entry 同步改过。
        let root_slot = match slot {
            Slot::Root(i) => {
                self.root = root2;
                Some(i)
            }
            Slot::Cluster { .. } => None,
        };
        self.cache_clus = 0;
        self.free_dirty = true;
        self.record_seq(key, root_slot);
        // ② 链上各簇标 Free，改动扇区落盘。
        let mut fat2 = self.fat.clone();
        self.free_chain(&mut fat2, first);
        // FAT 镜像只在全过时装：半途失败时盘面 FAT 只改了一部分，以镜像为准会与
        // 盘面不符——空闲缓存已置脏，STATFS 走盘面复扫。
        //
        // 目录项此刻已在盘面标删：放链这次没写成就记成欠账，下一次落盘先补放——不记的话
        // 这条链在内存与盘面都永远占着，删掉的空间再也回不来（2026-12-09 宿主挂具
        // 实抓：3 簇文件的删除在第 2 次写上失败，之后空闲数少了 3 簇再没回来）。
        if !self.write_fat_delta(&mut fat2) {
            if (2..2 + self.bpb.cluster_count).contains(&first) {
                self.owed_chains.push(first);
            }
            return ST_BAD;
        }
        self.install_fat(fat2);
        berry_fsproto::ST_OK
    }

    /// LIST 续列：未被 RAM 影子的 FAT 根名（文件 + 目录，显示形）接在
    /// RAM 名后，LIST_MAX 同帽截断（截断可见，client 侧不误判穷尽）。
    /// 影子源 = RAM 根名全表**含目录**（C-0 刀 2 起 mkdir 可建 8.3 形目录
    /// 名——overlay 上层遮下层通则，LIST 去重不破）。
    /// `sep` = 续列分隔符：LIST 面 `b' '`（v1 同形）；READDIR 根面 NUL
    /// （C-1 刀 4——与调用方首段渲染的分隔符一致）。
    pub fn append_names(&self, ram_root: &[&[u8]], buf: &mut [u8], n0: usize, sep: u8) -> usize {
        let mut n = n0;
        for i in 0..self.bpb.root_entries as usize {
            let e = &self.root[i * 32..i * 32 + 32];
            let f = match dir_entry(e) {
                Some(DirKind::File(f)) => f,
                // 目录名同列（刀 3——FAT 卷挂 /：根名全量；显示形无区分，
                // STAT/LOOKUP 可查 TYPE_DIR）。
                Some(DirKind::Dir(d)) => d,
                Some(DirKind::End) => break,
                _ => continue, // 卷标/LFN/删除项/畸形项
            };
            let mut tmp = [0u8; 12]; // 8.3 显示名最长 12（8+1+3）
            let dn = match fat11_display(&f.name, &mut tmp) {
                Some(dn) => dn,
                None => continue,
            };
            let disp = &tmp[..dn];
            if ram_root.iter().any(|rn| *rn == disp) {
                continue; // RAM 副本（文件/目录）已影子
            }
            let need = disp.len() + if n > 0 { 1 } else { 0 };
            if n + need > LIST_MAX {
                break;
            }
            if n > 0 {
                buf[n] = sep;
                n += 1;
            }
            buf[n..n + disp.len()].copy_from_slice(disp);
            n += disp.len();
        }
        // 未落盘的 staging 名尾接（规则单一实现 [`Self::staged_display_in`]）。
        if let Some((tmp, dn)) = self.staged_display_in(DirRef::Root, None, ram_root) {
            let disp = &tmp[..dn];
            let need = disp.len() + if n > 0 { 1 } else { 0 };
            if n + need <= LIST_MAX {
                if n > 0 {
                    buf[n] = sep;
                    n += 1;
                }
                buf[n..n + disp.len()].copy_from_slice(disp);
                n += disp.len();
            }
        }
        n
    }

    /// 未落盘的 staging 名的显示形（LIST / READDIR 的尾项；返回 8.3 显示名缓冲
    /// 与有效长）：事务的文件在这个目录里（`dir`）、盘上无此名才列——已 commit 的
    /// 不重复；staged 名恒 8.3 显示形，RAM 同名项（含 8.3 形目录——刀 2 起新面）
    /// 同样影子它：staging 撞 RAM 目录名时不双列。`on_disk` = 「盘上有这个名」
    /// （根目录缺省现查镜像；子目录由走目录链的调用方查了传进来）。
    fn staged_display_in(
        &self,
        dir: DirRef,
        on_disk: Option<bool>,
        ram_root: &[&[u8]],
    ) -> Option<([u8; 12], usize)> {
        let s = self.staging.as_ref()?;
        if s.parent != dir {
            return None;
        }
        let n11 = &s.key.last();
        let on_disk = on_disk.unwrap_or_else(|| self.lookup11(n11).is_some());
        if on_disk {
            return None;
        }
        let mut tmp = [0u8; 12];
        let dn = fat11_display(n11, &mut tmp)?;
        if ram_root.iter().any(|rn| *rn == &tmp[..dn]) {
            return None;
        }
        Some((tmp, dn))
    }

    /// 根目录区（内存镜像）的字节长：root_entries × 32（init 已断言它不超
    /// 动态副本帽；镜像按 BPB 实长分配）。
    fn root_bytes(&self) -> usize {
        (self.bpb.root_entries as usize * 32).min(self.root.len())
    }

    /// 根 overlay 全景里 FAT 份的项数（STAT 根 size 口径 = 子项数——RAM 份
    /// 由调用方加上）：未被 RAM 影子的根目录项（文件 + 目录）+ 尾接的
    /// staging 名。零块 RPC。
    pub fn count_root_names(&self, ram_root: &[&[u8]]) -> usize {
        let mut n = 0usize;
        dir_scan(&self.root[..self.root_bytes()], &mut 0, Some(ram_root), &mut |_, _| {
            n += 1;
            true
        });
        n + self.staged_display_in(DirRef::Root, None, ram_root).iter().count()
    }

    /// 根 overlay 全景里 FAT 份的一页（READDIR 根面分页）：自第 `start` 个
    /// 可见 FAT 项起往 `page` 追加（未被 RAM 影子的根名——文件与目录，
    /// 显示形与类型；盘面项列尽后尾接未落盘的 staging 名，序同 LIST）。
    /// 返回 more = 还有没进页的项。零块 RPC（根目录区在内存镜像里）。
    pub fn append_names_page(&self, ram_root: &[&[u8]], page: &mut DirPage, start: usize) -> bool {
        let mut skip = start;
        if dir_scan(&self.root[..self.root_bytes()], &mut skip, Some(ram_root), &mut |name, is_dir| {
            page.push(name, ty_of(is_dir))
        }) == DirScan::Full
        {
            return true; // 页满：被拒的那一项起留给下一页
        }
        if skip > 0 {
            return false; // start 落在目录尾之后（两页之间目录缩了）
        }
        match self.staged_display_in(DirRef::Root, None, ram_root) {
            Some((tmp, dn)) => !page.push(&tmp[..dn], TYPE_FILE),
            None => false,
        }
    }

    /// v2 STAT/LOOKUP 回落面（C-0 刀 2 单段 / 刀 3 多段）：单段 = staging
    /// 优先于已 commit（读写一致性按最新内容计）+ 内存根镜像——零块 RPC，
    /// 会话毒化面天然不涉及（stat11 语义零漂移）；多段 = resolve 链走查
    /// （子项表在盘上——毒化/链断诚实 Bad）。目录回 TYPE_DIR（size 0）。
    pub fn stat(&mut self, path: &[u8]) -> FatStat {
        // 暂存槽里正有这条路径的写事务：读写一致性按最新内容计（根目录与子目录同律）。
        if let Some(s) = self.staging.as_ref() {
            if txn_key_of(path).is_some_and(|k| k == s.key) {
                return FatStat::Ok(TYPE_FILE, s.buf.len() as u32);
            }
        }
        if !path.contains(&0) {
            let n11 = match name_to_fat11(path) {
                Some(n) => n,
                None => return FatStat::Noent,
            };
            return match self.find_root(&n11) {
                Some(DirKind::File(f)) => FatStat::Ok(TYPE_FILE, f.size),
                Some(DirKind::Dir(_)) => FatStat::Ok(TYPE_DIR, 0),
                // find_root 只产 File/Dir/None——Skip/End 是其内部迭代面，
                // 防御性兜底与未命中同义。
                _ => FatStat::Noent,
            };
        }
        match self.resolve(path) {
            FatPath::File(f) => FatStat::Ok(TYPE_FILE, f.size),
            FatPath::Dir(_) => FatStat::Ok(TYPE_DIR, 0),
            FatPath::Noent => FatStat::Noent,
            FatPath::Bad => FatStat::Bad,
        }
    }

    /// STATFS 应答（C-2 刀 2）：几何全取 BPB 真值源；空闲簇数走 dirty 缓存
    /// ——脏（首次/commit 后）则整读盘面 FAT0（fat_sz 扇区逐 RPC，smoke
    /// FAT12 卷 = 2 次）+ [`count_free_clusters`] 重建后清位，净则直接用
    /// （df 高频面零 RPC——净缓存不涉 RPC，blk 会话毒化后仍可服务：fsmgr
    /// 是卷唯一写者，毒化后 commit 恒 ST_BAD，缓存不会再过期 = 冻结真值）。
    /// 重读进局部 scratch 不动 `self.fat` 镜像（见 `free_dirty` 字段注——
    /// 盘面/镜像两不混源）；RPC 失败/毒化/畸形计数拒 = Bad（诚实 ST_BAD，
    /// 服务不死）。
    pub fn statfs(&mut self, rep: &mut [u8; 256], txid: u32) -> FatStatfs {
        if self.free_dirty {
            // 盘面 FAT0 复扫缓冲（堆——FAT16 大卷至 128KiB，不能上栈；init 帽已断言 ≤ FAT_CAP）
            let mut fat_buf = vec![0u8; self.bpb.fat_sz as usize * SECTOR_SZ];
            let base = self.bpb.hidden as u64 + self.bpb.fat_sector as u64;
            let mut sec = [0u8; SECTOR_SZ];
            for i in 0..self.bpb.fat_sz as u64 {
                if !self.read_sector(base + i, &mut sec) {
                    return FatStatfs::Bad; // 毒化（read_sector 内已 loud）/干净失败
                }
                let o = i as usize * SECTOR_SZ;
                fat_buf[o..o + SECTOR_SZ].copy_from_slice(&sec);
            }
            let n = match count_free_clusters(
                &fat_buf[..],
                self.bpb.cluster_count,
                self.bpb.fat_bits,
            ) {
                Some(n) => n,
                // 畸形 FAT（保留值落文件簇位/切片短）——上报真值不猜（count
                // 契约），与 alloc 扫描的跳过面分立。
                None => return FatStatfs::Bad,
            };
            // 挂载对账钉住的簇：内存里已占、盘面仍 Free——盘面真值把它们算成空闲，扣掉。
            // （撕裂文件覆写 / 删除后簇真正空出来：内存里也成了 Free，这里就不再扣。）
            let bits = self.bpb.fat_bits;
            let held = self
                .pinned
                .iter()
                .filter(|&&c| {
                    matches!(fat_entry(&self.fat, c, bits), Some(FatEntry::Eoc))
                        && matches!(fat_entry(&fat_buf, c, bits), Some(FatEntry::Free))
                })
                .count() as u32;
            self.free_cache = n.saturating_sub(held);
            self.free_dirty = false;
        }
        let s = Statfs {
            total_sectors: self.bpb.total,
            spc: self.bpb.spc as u32,
            cluster_count: self.bpb.cluster_count,
            free_clusters: self.free_cache,
            sector_sz: self.bpb.bps as u32, // init 帽已断言 == 512
        };
        match encode_reply_statfs(rep, txid, &s) {
            Some(n) => FatStatfs::Served(n),
            None => trap(), // rep 256B ≥ 21——编码 None = 内部不变量破，不静默
        }
    }

    /// 根目录 8.3 名查找（类型感知——目录项也命中；End 即停；畸形项跳过）。
    /// [`Self::lookup11`] 的读面泛化（刀 3）；写面（commit 旧链 collect /
    /// staging 判定）仍用 lookup11 的 File-only 语义。
    fn find_root(&self, n11: &[u8; 11]) -> Option<DirKind> {
        for i in 0..self.bpb.root_entries as usize {
            let e = &self.root[i * 32..i * 32 + 32];
            match dir_entry(e) {
                Some(DirKind::File(f)) if &f.name == n11 => return Some(DirKind::File(f)),
                Some(DirKind::Dir(d)) if &d.name == n11 => return Some(DirKind::Dir(d)),
                Some(DirKind::End) => return None,
                _ => {}
            }
        }
        None
    }

    /// FAT 面多段路径走查（NUL 分段；C-0 刀 3 读面）：根（内存镜像）→ 逐
    /// 中段须目录（簇链逐簇载入扫子项表）→ 终段定类。中段文件 / 非 8.3 段
    /// / 未命中 = Noent（fstree mid_segment_file_unreachable 同义）；毒化 /
    /// RPC 失败 / 链断 = Bad。子项表走查复用单簇缓存（load_clus）——与
    /// serve 同一缓存面，顺序请求无重复 RPC。
    fn resolve(&mut self, path: &[u8]) -> FatPath {
        if !self.sess_ok {
            return FatPath::Bad; // 会话毒化——子项表在盘上，不走查就是编数据
        }
        let segs: Vec<&[u8]> = path.split(|&b| b == 0).collect();
        if segs.iter().any(|s| s.is_empty()) {
            return FatPath::Noent; // 防御面（parse 层 nlen/段帽在前）
        }
        let last = segs.len() - 1;
        let mut cur: Option<DirFile> = None; // 当前目录（None = 根）
        for (i, seg) in segs.iter().enumerate() {
            let n11 = match name_to_fat11(seg) {
                Some(n) => n,
                None => return FatPath::Noent, // 非 8.3 段 = RAM 名字空间
            };
            let kind = match cur {
                None => self.find_root(&n11),
                Some(d) => match self.scan_chain(&d, &n11) {
                    ChainScan::Found(k) => Some(k),
                    ChainScan::Missing => None,
                    ChainScan::Bad => return FatPath::Bad,
                },
            };
            match kind {
                Some(DirKind::Dir(d)) if i < last => cur = Some(d), // 中段目录：下行
                Some(DirKind::File(f)) if i == last => return FatPath::File(f),
                Some(DirKind::Dir(d)) if i == last => return FatPath::Dir(d),
                // 中段文件（不可达）/ 未命中 / 空目录作中段
                _ => return FatPath::Noent,
            }
        }
        FatPath::Noent // 不可达（segs 非空必进循环且必 return）——防御面
    }

    /// 目录子项表扫描：簇链逐簇载入（单簇缓存）找 8.3 名。空目录（首簇
    /// 0）= Missing；链长帽 DIR_CHAIN_MAX（环状 FAT 钉死）；EOC 表尽 =
    /// Missing；Free/Bad/域外 = Bad（链断）。
    fn scan_chain(&mut self, dir: &DirFile, n11: &[u8; 11]) -> ChainScan {
        let mut c = dir.first_clus;
        if c == 0 {
            return ChainScan::Missing; // 空目录（解码合法形）
        }
        let csz = self.cluster_sz();
        let max = 2 + self.bpb.cluster_count;
        if !(2..max).contains(&c) {
            return ChainScan::Bad;
        }
        for _ in 0..DIR_CHAIN_MAX {
            if !self.load_clus(c) {
                return ChainScan::Bad;
            }
            for i in 0..csz / 32 {
                let e = &self.cache[i * 32..i * 32 + 32];
                match dir_entry(e) {
                    Some(DirKind::File(f)) if &f.name == n11 => {
                        return ChainScan::Found(DirKind::File(f))
                    }
                    Some(DirKind::Dir(d)) if &d.name == n11 => {
                        return ChainScan::Found(DirKind::Dir(d))
                    }
                    Some(DirKind::End) => return ChainScan::Missing, // 表终结
                    _ => {}
                }
            }
            match fat_entry(&self.fat, c, self.bpb.fat_bits) {
                Some(FatEntry::Next(v)) if (2..max).contains(&v) => c = v, // 下一簇
                Some(FatEntry::Eoc) => return ChainScan::Missing, // 链尾表尽
                _ => return ChainScan::Bad, // Free/Bad/保留值/域外——链断
            }
        }
        ChainScan::Missing // 链长越帽——按未中收（确定性优先）
    }

    /// v2 READDIR 的 FAT 回落（刀 3）的分页形：路径解析为 FAT 目录 → 簇链
    /// 逐簇载入（单簇缓存）扫子项表，自第 `start` 个可见项起把显示名 + 类型
    /// 追加进 `page`，页满即止。文件 = NotDir；未命中 = Noent；毒化 / RPC
    /// 失败 / 链断 = Bad；空目录、0x00 终结项、链尾、链长越帽
    /// [`DIR_CHAIN_MAX`] = Names(false)（目录尽——越帽的簇 v1 不可达）。
    /// 每页都从头走一遍链（最多 16 簇 = 16 次整簇读；缓存只留一簇），目录
    /// 上界 16 × 64 项下页数两位数——v1 接受，游标随 v2 裁决。
    pub fn readdir_page(&mut self, path: &[u8], page: &mut DirPage, start: usize) -> FatList {
        self.visit_dir(path, &[], start, &mut |name, ty| page.push(name, ty))
    }

    /// 私有根在卷上是子目录。沿用同一条有界簇链扫描，先排除 RAM 同名项，再计
    /// 可见项序。emit 返回 false 即停；计数调用方可以一次走完，不重复分页扫盘。
    pub(crate) fn visit_dir(
        &mut self,
        path: &[u8],
        shadow: &[&[u8]],
        start: usize,
        emit: &mut dyn FnMut(&[u8], u8) -> bool,
    ) -> FatList {
        let d = match self.resolve(path) {
            FatPath::Dir(d) => d,
            FatPath::File(_) => return FatList::NotDir,
            FatPath::Noent => return FatList::Noent,
            FatPath::Bad => return FatList::Bad,
        };
        let dir = DirRef::Chain(d.first_clus);
        if d.first_clus == 0 {
            return self.visit_staged_tail(dir, shadow, start, emit); // 空目录（无簇）
        }
        let csz = self.cluster_sz();
        let max = 2 + self.bpb.cluster_count;
        let mut skip = start;
        let mut c = d.first_clus;
        for _ in 0..DIR_CHAIN_MAX {
            if !self.load_clus(c) {
                return FatList::Bad;
            }
            match dir_scan(&self.cache[..csz], &mut skip, Some(shadow), &mut |name, is_dir| {
                emit(name, ty_of(is_dir))
            }) {
                DirScan::Continue => {}
                DirScan::Full => return FatList::Names(true), // 页满：被拒项起留下一页
                // 表终结：目录尽——这个目录里正写着、还没落盘的文件尾接进页。
                DirScan::End => return self.visit_staged_tail(dir, shadow, skip, emit),
            }
            match fat_entry(&self.fat, c, self.bpb.fat_bits) {
                Some(FatEntry::Next(v)) if (2..max).contains(&v) => c = v, // 下一簇
                Some(FatEntry::Eoc) => break, // 链尾表尽
                _ => return FatList::Bad, // Free/Bad/保留值/域外——链断
            }
        }
        self.visit_staged_tail(dir, shadow, skip, emit) // 链尾 / 链长越帽：目录尽
    }

    /// 目录尽之后：这个目录里若正有未落盘的写事务文件（盘上还没有它），尾接进页。
    /// `skip > 0` 表示调用方的 `start` 落在盘面尾之后（目录尾之后或两页之间目录缩了），
    /// 与根目录 `append_names_page` 同律：不得重复吐出暂存项，直接回 `false`。
    /// 回 more（页满装不下 = true，客户端续取时它就是下一页的首项）。
    fn visit_staged_tail(
        &mut self,
        dir: DirRef,
        shadow: &[&[u8]],
        skip: usize,
        emit: &mut dyn FnMut(&[u8], u8) -> bool,
    ) -> FatList {
        if skip > 0 {
            return FatList::Names(false);
        }
        let Some(s) = self.staging.as_ref() else {
            return FatList::Names(false);
        };
        if s.parent != dir {
            return FatList::Names(false);
        }
        let last = s.key.last();
        let Ok(found) = self.dir_lookup(dir, &last) else {
            return FatList::Bad;
        };
        match self.staged_display_in(dir, Some(found.is_some()), shadow) {
            Some((tmp, dn)) => FatList::Names(!emit(&tmp[..dn], TYPE_FILE)),
            None => FatList::Names(false),
        }
    }

    /// 根目录 8.3 名查找（End 即停；畸形项跳过）。
    fn lookup11(&self, n11: &[u8; 11]) -> Option<DirFile> {
        for i in 0..self.bpb.root_entries as usize {
            let e = &self.root[i * 32..i * 32 + 32];
            match dir_entry(e) {
                Some(DirKind::File(f)) if &f.name == n11 => return Some(f),
                Some(DirKind::End) => return None,
                _ => {}
            }
        }
        None
    }

    /// off 起一片：协议窗（CHUNK）、文件尾、簇界三取小；簇不在缓存则整簇
    /// 读入（单簇缓存给顺序读局部性）。编码 None（算术出界）= 服务端 bug
    /// → trap（不静默）。
    fn serve(
        &mut self,
        f: &DirFile,
        off: usize,
        size: usize,
        rep: &mut [u8; 256],
        txid: u32,
    ) -> GetRes {
        if off >= size {
            return match encode_reply_get(rep, txid, off as u32, &[], false) {
                Some(n) => GetRes::Served(n),
                None => trap(),
            };
        }
        let csz = self.cluster_sz();
        let clus = match self.nth_clus(f.first_clus, (off / csz) as u32) {
            Some(c) => c,
            None => return GetRes::Bad, // 链断（EOC 早到/坏簇/簇号域外）
        };
        if !self.load_clus(clus) {
            return GetRes::Bad;
        }
        let in_off = off % csz;
        let end = (off + CHUNK).min(size).min(off - in_off + csz);
        let more = end < size;
        let d = &self.cache[in_off..in_off + (end - off)];
        match encode_reply_get(rep, txid, off as u32, d, more) {
            Some(n) => GetRes::Served(n),
            None => trap(),
        }
    }

    /// staging GET 切片（RAM handle_get 同语义：off ≥ len → 空片收尾；
    /// 否则 ≤CHUNK 窗 + more。服务端不变量 more=true ⇒ dlen ≥ 1）。
    /// 编码 None（算术出界）= 服务端 bug → trap（不静默）。
    fn serve_slice(&self, buf: &[u8], off: u32, rep: &mut [u8; 256], txid: u32) -> GetRes {
        let off = off as usize;
        let (slice, more) = if off >= buf.len() {
            (&buf[buf.len()..], false) // 空片收尾
        } else {
            let end = (off + CHUNK).min(buf.len());
            (&buf[off..end], end < buf.len())
        };
        match encode_reply_get(rep, txid, off as u32, slice, more) {
            Some(n) => GetRes::Served(n),
            None => trap(),
        }
    }

    /// 整文件读出（stage_trunc 截断面用；簇界步进——与 serve 同几何）。
    fn read_all(&mut self, f: &DirFile) -> Option<Vec<u8>> {
        let size = f.size as usize;
        let csz = self.cluster_sz();
        let mut out = Vec::with_capacity(size);
        let mut off = 0usize;
        while off < size {
            let clus = self.nth_clus(f.first_clus, (off / csz) as u32)?;
            if !self.load_clus(clus) {
                return None;
            }
            let in_off = off % csz;
            let end = (off - in_off + csz).min(size); // 簇界或文件尾
            out.extend_from_slice(&self.cache[in_off..in_off + (end - off)]);
            off = end;
        }
        Some(out)
    }

    /// 链走 n 步（n ≤ FILE_SIZE_MAX/最小簇 = 有界；环状 FAT 也被步数钉死）。
    fn nth_clus(&self, first: u32, n: u32) -> Option<u32> {
        let max = 2 + self.bpb.cluster_count;
        if !(2..max).contains(&first) {
            return None;
        }
        let mut c = first;
        for _ in 0..n {
            c = match fat_entry(&self.fat, c, self.bpb.fat_bits) {
                Some(FatEntry::Next(v)) if (2..max).contains(&v) => v,
                _ => return None, // EOC 早到/Free/Bad/保留值/切片界外
            };
        }
        Some(c)
    }

    /// 整簇入缓存（spc 个扇区顺序 RPC；命中即免）。
    fn load_clus(&mut self, clus: u32) -> bool {
        if self.cache_clus == clus {
            return true;
        }
        let max = 2 + self.bpb.cluster_count;
        if !(2..max).contains(&clus) {
            return false;
        }
        // 覆写缓存前先作废旧簇标签：若第 0 扇区写入缓存后、后续扇区读失败（干净失败，
        // 会话未毒化），旧 cache_clus 留着会让下次读旧簇直接命中被撕裂的缓存、发生静默
        // 跨文件/跨目录数据污染（2026-12-08 宿主挂具实抓）。
        self.cache_clus = 0;
        let first = self.clus_lba(clus);
        let mut sec = [0u8; SECTOR_SZ];
        for i in 0..self.bpb.spc as u64 {
            if !self.read_sector(first + i, &mut sec) {
                return false;
            }
            let o = i as usize * SECTOR_SZ;
            self.cache[o..o + SECTOR_SZ].copy_from_slice(&sec);
        }
        self.cache_clus = clus;
        true
    }

    /// 经 vblk 读一个扇区（Poison = 会话毒化——此后 FAT 面确定性 ST_BAD）。
    fn read_sector(&mut self, lba: u64, out: &mut [u8; SECTOR_SZ]) -> bool {
        if !self.sess_ok {
            return false;
        }
        match rpc_read(self.h, self.vmo, lba, out) {
            RpcRes::Ok => true,
            RpcRes::Fail => false, // 干净失败——会话仍同步，不毒化
            RpcRes::Poison => {
                self.sess_ok = false;
                println!("fsmgr: fat rpc lost"); // loud 一次（此后 ST_BAD 降级）
                false
            }
        }
    }

    fn cluster_sz(&self) -> usize {
        self.bpb.spc as usize * SECTOR_SZ
    }

    /// 经 vblk 写一个扇区（毒化语义同 read_sector：Poison → sess_ok=false
    /// + loud 一行，此后 FAT 写面确定性 ST_BAD）。
    fn write_sector(&mut self, lba: u64, src: &[u8; SECTOR_SZ]) -> bool {
        if !self.sess_ok {
            return false;
        }
        match rpc_write(self.h, self.vmo, lba, src) {
            RpcRes::Ok => true,
            RpcRes::Fail => false, // 干净失败——会话仍同步，不毒化
            RpcRes::Poison => {
                self.sess_ok = false;
                println!("fsmgr: fat rpc lost"); // loud 一次（此后 ST_BAD 降级）
                false
            }
        }
    }

    /// 簇号 → 盘绝对 LBA（hidden 前缀 + 卷 data 区 + 簇偏；load_clus 同式
    /// 收敛于此——commit 数据落盘与簇读单一折算点）。
    fn clus_lba(&self, clus: u32) -> u64 {
        self.bpb.hidden as u64
            + self.bpb.data_sector as u64
            + (clus as u64 - 2) * self.bpb.spc as u64
    }
}

/// 子项是否目录 → READDIR 应答类型字节。
fn ty_of(is_dir: bool) -> u8 {
    if is_dir { TYPE_DIR } else { TYPE_FILE }
}

/// 把暂存缓冲长到 `len` 字节（新增部分为零；`len ≤ buf.len()` 时不动——绝不静默截短：
/// 2026-12-08 随机交错模型测实抓，`open_txn_on_disk` 在闲置落盘后从文件头部/中部续写时
/// 直接调用本函数，`buf.resize` 把文件尾部静默截掉）。容量按 `staging_capacity` 按 64 KiB
/// 整步扩、不翻倍：`Vec::resize` 的倍增会把 1 MiB 文件的容量顶到 1.5 MiB、扩容瞬时要旧块
/// 加新块 2.25 MiB，在本服务的 4 MiB 静态堆里贴顶（大文件刀，2026-12-03）；按步长长，
/// 稳态容量不超过文件加一步，瞬峰是两倍现用量加一步。调用方保证 `len` 不超协议帽。
fn grow_zero(buf: &mut Vec<u8>, len: usize) {
    if len <= buf.len() {
        return;
    }
    let cap = staging_capacity(buf.capacity(), len);
    if cap > buf.capacity() {
        buf.reserve_exact(cap - buf.len());
    }
    buf.resize(len, 0);
}

/// 新 staging 槽内容（off 起写 data，前段零填）。
fn stage_buf(off: u32, data: &[u8], end: usize) -> Vec<u8> {
    let mut buf = vec![0u8; end];
    buf[off as usize..end].copy_from_slice(data);
    buf
}

/// now = clock_read（失败 trap——时钟是启动关键原语，main 同款）。
fn now() -> u64 {
    let mut t = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t) != 0 {
        trap();
    }
    t
}
