//! berry-fsproto —— fs 服务 RPC 协议纯函数库（P6 A-1，`berry-loader` 先例：
//! 「解析器即产品」，零分配、零 unsafe、零依赖，输入只借用）。
//!
//! ## Overview (for crates.io users)
//!
//! Wire protocol for the [BerryOS](https://github.com/miuiadmin/BerryOS)
//! filesystem-service RPC: 10 ops (incl. v2 NUL-segment paths and
//! STATFS), strict request/reply byte layouts with a 4-byte
//! transaction id (txid) echoed in every reply. Pure no_std
//! encoder/parser, host-testable; protocol-only — channel/wait
//! semantics live at each end of the wire. "The parser is the
//! product": host unit tests cover the full error surface.
//!
//! Status: experimental — the byte layouts move with the BerryOS v1
//! services. Repo docs are mostly zh-CN.
//!
//! 拓扑：fsmgr（RAM-fs 服务，`user/bins/fsmgr`）持通道一端，bsh 持对端
//! dup（env 块 gift[3] 交付，见 svcmgr P6 段）——**单对双向**（send(A)→B 队
//! / send(B)→A 队）+ **严格串行 RPC**（一请求一应答，队列深 1 用量，无乱序
//! 死锁面）。本库只定字节布局与编解码，通道/等待语义在两端各自实现。
//!
//! **txid（P1-1 请求号）**：公共头带 4 字节请求号——client 发请求时自增
//! 取号（berry-fsclient `rpc`）、服务端应答原样回显（fsmgr）、client 收侧
//! 按号匹配。0 保留（服务端对取不出 txid 的截断帧回显 0；真请求永不取
//! 0，错配即弃）。它原是共享应答队列时代的协议级防线（同一 fs_a dup 多
//! 授，并发 client 交叠时应答混流，按号甄别弃收他者的应答）；fs 私有应
//! 答通道刀（2026-11-30）之后每个请求自带一条一次性应答通道，应答各走
//! 各的，请求号只剩对账（私有通道上对不上 = 协议破缺）。
//!
//! **随行句柄（不在字节流里）**：每个请求恰带 1 个——客户端新建的应答通
//! 道的一端，fsmgr 往它答、答完即关；写请求（PUT/TRUNC）再带 1 个——写
//! 者自身 Process 句柄的副本，fsmgr 据此认写事务的主人死活（没带 = 主人
//! 不明）。不带应答通道的请求 fsmgr 丢弃、不应答。
//!
//! **写事务（一次只许一个）**：PUT/TRUNC 的请求号之后多 4 字节 `held`
//! （调用者手里攥着的事务号，0 = 没有），它们的应答是 [`WR_HDR`] 字节的
//! [`encode_reply_wr`]（多 4 字节 `now` = 这次写之后攥着的事务号）；判
//! 法的纯逻辑在 [`write_txn`]，忙回 [`ST_BUSY`]。
//!
//! **写事务闲置自动落盘（2026-12-01）**：事务这么久没有续写
//! （[`write_txn::IDLE_FLUSH_NS`]），fsmgr 就替主人把它落盘、把槽让出来——别的
//! 写者不必等到帽；主人回过头来再写时带着原事务号，fsmgr 把文件从盘上读回
//! 接着写、换发新事务号（应答的 `now`）。落盘之后这个文件被别的写者重写过
//! 的，这一次写不续，回 [`ST_CONFLICT`]。
//!
//! 消息 = channel inline（≤256B，内核 `CHAN_MSG_MAX` 同值），数据分片粒度
//! [`CHUNK`]=192（libc `console_write`/berry-exec feeder 同款——inline 帽
//! 256 留协议头余量）。全数值 LE。**公共头（双向同构）= `[op|st u8]
//! [txid u32]` 恰 [`HDR`]=5 字节**。布局（全定宽）：
//!
//! - 请求 `[op u8][txid u32][nlen u8][name nlen B]…`：
//!   - PUT(1)：`…[off u32][dlen u8][data dlen B]`（≤CHUNK——写侧分片）
//!   - TRUNC(2)：`…[size u32]`（定长；size=0 兼 create）
//!   - GET(3)：`…[off u32]`（→ 应答 192B 窗 + more 链，读侧循环拼全量）
//!   - LIST(4)：`[op][txid]` 恰 5 字节（尾随字节 = 野值拒）
//! - 应答 `[st u8][txid u32]…`：st = [`ST_OK`]/[`ST_NOENT`]/[`ST_FULL`]/[`ST_BAD`]；
//!   **错误应答（st≠0）全 op 同形 = 恰 5 字节**（st + 回显 txid）：
//!   - PUT/TRUNC 应答：恰 5 字节（成功面 = `[0][txid]`）
//!   - GET 应答（st=0）：`[0][txid][off u32][dlen u8][more u8][data dlen B]`
//!   - LIST 应答（st=0）：`[0][txid][dlen u8][names dlen B]`（空白连接的名列）
//!
//! GET/GET 应答按**请求种类**各自解析（客户端知道自己发了什么——RPC 模型
//! 下无全局回复判别字；`parse_reply_get`/`parse_reply_list`/
//! `parse_reply_dir` 分立函数）。
//! 错误面（截断/野值/尾随字节）host 单测全盖——「AI 测试友好化」：协议
//! 正确性不依赖 QEMU 就能验证。
//!
//! v2（C-0）：名域从「单名」升 **NUL 分段路径整串**（总长 ≤[`PATH_MAX`]、
//! 段数 ≤[`PATH_DEPTH_MAX`]、每段 ≤[`NAME_MAX`]，空段/首尾 NUL 拒——env
//! 块 argv 字节串先例）；**单段路径与 v1 名逐字节同形（D2 零迁移——txid
//! 头对两代一致追加，同形性保持）**，多段 NUL 串即新形态。新五 op 请求均
//! `[op][txid][nlen][path]` 起（LOOKUP/MKDIR/UNLINK/STAT 恰好到此、无尾随
//! 字段；READDIR 尾随 `start u32`——见下）：
//! - LOOKUP(5)：存在性 → 状态应答（5 字节）
//! - MKDIR(6)：建目录 → 状态应答（父缺 = ST_NOENT / 目标已在（文件或目录
//!   同拒）= ST_EXISTS / 帽尽 = ST_FULL）
//! - UNLINK(7)：删文件/空目录 → 状态应答（非空目录 = [`ST_NOEMPTY`]）
//! - READDIR(8)：目录项列**分页**（2026-11-29 分页刀）：请求
//!   `…[start u32]`（GET 的 off 同形——start = 目录内项序，首页 0）；应答
//!   （st=0）`[0][txid][dlen u8][more u8][names dlen B][ty k B]`——names =
//!   子名 NUL 连接（段内无 NUL 由路径校验构造保证，可分性免检），ty = 每
//!   名一字节类型（[`TYPE_FILE`]/[`TYPE_DIR`]，与 names 同序，k = 名数），
//!   more = 目录里还有后续项（client：start += k 续 READDIR）。一页的
//!   names 与 ty 合计以 [`DIR_PAGE_MAX`] 为帽，放不下的项留给下一页——目录
//!   再大也不丢项（此前的单 blob 按 [`LIST_MAX`] 截断，第 18 项以后看不见）。
//!   服务端不变量：more=true ⇒ 本页至少一项（空页 + more 是客户端的断链面）。
//!   两页之间目录被改动（RAM 树可写）时按项序续页可能重复或漏掉一项，
//!   重新列目录即正——v1 接受，目录快照随 v2 裁决。
//! - STAT(9)：→ `[0][txid][type u8][size u32]` 恰 10 字节（type =
//!   [`TYPE_FILE`]/[`TYPE_DIR`]）
//!
//! C-2 刀 2：
//! - STATFS(10)：卷级几何/空闲真值（df/statfs 面）——**无路径参**（v1 单
//!   FAT 卷、卷级），请求恰 5 字节（LIST 同形，尾随字节 = 野值拒）；应答
//!   （st=0）：`[0][txid][total u32][spc u32][cluster_count u32]
//!   [free_clusters u32][sector_sz u32]` 恰 25 字节（[`STATFS_REPLY_LEN`]）。
//!
//! PUT/TRUNC/GET 名域同升路径（多段 = 子目录内文件——服务端树 C-0 刀 2）。
//! 严格串行 RPC、编码器 None 拒绝契约、帽常量双侧同步义务三纪律照旧；
//! txid 回显是第四纪律（P1-1：应答必带、原样回显、畸形帧取不出回 0）。
//!
//! **空路径串（nlen=0）= 根寻址**（C-1 刀 5 立法）：读面三 op（LOOKUP/
//! READDIR/STAT）专属——encode 侧放行、parse 侧白名单对偶；服务端 fsmgr
//! 根特判（LOOKUP=OK / READDIR=overlay 并合 / STAT=(TYPE_DIR, 根项数)）。
//! 写面与 GET 拒空不变（根不可建/删/写，也不是文件读定向）。

#![cfg_attr(not(test), no_std)]


/// PUT：分片写（client：192B 片循环 + 尾随 TRUNC 定长）。
pub const OP_PUT: u8 = 1;
/// TRUNC：定长（size=0 兼 create——空输出重定向 `echo > f` 的建文件面）。
pub const OP_TRUNC: u8 = 2;
/// GET：分片读（client：off += dlen 循环到 more=0）。
pub const OP_GET: u8 = 3;
/// LIST：名列（空白连接，≤200B 容纳截断）。
pub const OP_LIST: u8 = 4;
/// LOOKUP：存在性探询（v2 路径面）。
pub const OP_LOOKUP: u8 = 5;
/// MKDIR：建目录（父须存在）。
pub const OP_MKDIR: u8 = 6;
/// UNLINK：删文件/空目录。
pub const OP_UNLINK: u8 = 7;
/// READDIR：目录项列。
pub const OP_READDIR: u8 = 8;
/// STAT：类型 + 尺寸。
pub const OP_STAT: u8 = 9;
/// STATFS：卷级几何/空闲（df/statfs 面——无路径参，v1 单 FAT 卷、卷级）。
pub const OP_STATFS: u8 = 10;
/// FORK_SANDBOX：仅 svcmgr 独占控制端受理，主端和私有文件端均拒绝。为 `$appdata` 应用派生隔离至 `/DATA/<APP_ID>/` 的专属 fs 通道（需随行 2 句柄：`[rep_h, sb_end]`）。
pub const OP_FORK_SANDBOX: u8 = 11;
/// RELEASE_SANDBOX：内部 experimental 控制面。请求头 txid 只作应答定位，
/// 负载携带原 FORK_SANDBOX 的 fork_txid；仅 FS_CONTROL 端可受理，成功确认后
/// 对应私端点即失效（随行恰 1 句柄 `[rep_h]`）。
pub const OP_RELEASE_SANDBOX: u8 = 12;

/// 应答状态：成功。
pub const ST_OK: u8 = 0;
/// 应答状态：目标不存在（GET）。
pub const ST_NOENT: u8 = 1;
/// 应答状态：帽尽（文件数 / 单文件尺寸）。
pub const ST_FULL: u8 = 2;
/// 应答状态：请求坏（解析失败——长度/野值/尾随字节）。
pub const ST_BAD: u8 = 3;
/// 应答状态：目录非空（UNLINK 删非空目录的专属拒面——与 ST_BAD 分立，
/// 「请求合法但语义拒绝」与「请求畸形」不混谈）。
pub const ST_NOEMPTY: u8 = 4;
/// 应答状态：目标已存在（MKDIR 建已存在的文件/目录——刀 2 起在册；
/// 与 ST_BAD 分立同理：语义拒绝 ≠ 畸形请求）。
pub const ST_EXISTS: u8 = 5;
/// 应答状态：忙——写事务被别的**活着的**进程占着（PUT/TRUNC 的专属拒面；
/// 一次只许一个写事务，客户端稍等重试，到帽才上交）。
pub const ST_BUSY: u8 = 6;
/// 应答状态：续写撞车——调用者攥着的事务已被闲置落盘，之后别的写者又重写过
/// 同一个文件（PUT/TRUNC 的专属拒面；这一次写不续了，盘上留着别人重写的完整
/// 版本——续下去会是两家的半截拼成的一个文件）。
pub const ST_CONFLICT: u8 = 7;

/// 公共头长（P1-1 起双向同构）：`[op|st u8][txid u32 LE]` 恰 5 字节——
/// 判别字 + 请求号。恰此 5 字节即完整消息的形态：LIST/STATFS 请求、
/// 写面之外的全部应答（成功与失败）；PUT/TRUNC 的应答是 [`WR_HDR`] 字节。
pub const HDR: usize = 5;

/// 写应答头长（PUT/TRUNC 专属）：`[st u8][txid u32 LE][now u32 LE]` 恰 9 字节
/// ——`now` = 这次写之后调用者手里攥着的写事务号（0 = 没有）。写面之外的
/// 应答仍是恰 [`HDR`] 字节的状态面（[`encode_reply_status`]）。
pub const WR_HDR: usize = HDR + 4;

/// 数据分片粒度：单消息数据上限（channel inline 帽 256 − GET 应答头
/// 11 − 名帽 48 = 197 余量内的定值；PUT 请求 worst = 头 6 + 名 48 +
/// off/dlen 5 + 192 = 251 亦在帽内）。
pub const CHUNK: usize = 192;
/// 一帧 PUT 请求除路径与数据之外的固定开销（字节）：`WR_HDR(9) + nlen(1) + off(4) + dlen(1) = 15`。
pub const PUT_OVERHEAD: usize = WR_HDR + 1 + 5;

/// 给定消息缓冲长度 `buf_len`（如通道帽 256）与路径字节数 `path_len`，单帧 PUT 最多能装多少字节数据
/// （夹到 [`CHUNK`]；缓冲连头与路径都放不下时返 0）。
///
/// 由来：单段名最坏 `NAME_MAX = 48` 时 `15 + 48 + 192 = 255 ≤ 256`，一片恰好装满；v2 升多段路径后
/// 合法路径最长 `PATH_MAX = 128`，当 `path_len ≥ 50` 时 `15 + path_len + CHUNK > 256`——整片 `CHUNK`
/// 放不进 256 字节通道消息。客户端据此按帧上限自动分片（对 `PATH_MAX = 128` 仍可装 113 字节/帧）。
pub const fn put_data_cap(buf_len: usize, path_len: usize) -> usize {
    let hdr = PUT_OVERHEAD.saturating_add(path_len);
    let avail = buf_len.saturating_sub(hdr);
    if avail < CHUNK { avail } else { CHUNK }
}
/// 段名帽（路径单段长度上界；段内 NUL 天然不可——NUL 即分隔符。v1 名 =
/// 单段路径，同形同帽——D2 兼容根基）。
pub const NAME_MAX: usize = 48;
/// 路径总长帽（v2：NUL 分段整串含分隔符；nlen u8 上界 255 内的执法位）。
pub const PATH_MAX: usize = 128;
/// 路径深度帽（段数上限，根不计——`a\0b\0c` 深 3）。
pub const PATH_DEPTH_MAX: usize = 8;
/// 单文件尺寸帽（服务端执法；客户端 GET 循环同值兜底 more 失控面）。
///
/// 2026-12-03 起由 16 KiB 放到 1 MiB（大文件刀）：协议域（off/size u32、分片
/// [`CHUNK`]）本就装得下，卡在 16 KiB 的是两处实现面——内存树的静态堆预算
/// （`berry_fstree::RAM_FILE_SIZE_MAX`，仍是 16 KiB，先于本帽到顶）与 fsmgr
/// 整件暂存的缓冲（现在按 [`STAGING_STEP`] 整步扩容，1 MiB 文件在 4 MiB 服务
/// 堆内瞬峰约 2.1 MiB）。客户端 lseek 的偏移域、bsh 脚本装载帽各随自己的实现
/// 定：前者同本帽，后者仍是 16 KiB。
pub const FILE_SIZE_MAX: usize = 1024 * 1024;
/// 整件暂存缓冲的扩容步长（字节）：目标容量按它向上取整、不翻倍——`Vec::resize`
/// 的倍增扩容在 1 MiB 文件上会把容量顶到 1.5 MiB、扩容瞬时要旧块加新块 2.25 MiB；
/// 按步长长，稳态容量不超过文件加一步，瞬峰是两倍现用量加一步。
pub const STAGING_STEP: usize = 64 * 1024;

/// 整件暂存缓冲的目标容量：现容量 `cap` 装得下 `need` 就原样回（不缩）；装不下
/// 按 [`STAGING_STEP`] 向上取整；`need` 超过 [`FILE_SIZE_MAX`] 夹到帽（调用方先
/// 判帽报 [`ST_FULL`]，这里只是防御兜底）。
pub const fn staging_capacity(cap: usize, need: usize) -> usize {
    let need = if need > FILE_SIZE_MAX { FILE_SIZE_MAX } else { need };
    if need <= cap {
        return cap;
    }
    (need + STAGING_STEP - 1) / STAGING_STEP * STAGING_STEP
}
/// 文件数帽（服务端执法；静态堆 256KiB 预算内 9×16KiB=144KiB 稳态 + Vec
/// 增长 transient）。C-2 刀 2 起 9 = 8 用户可用 + 1 启动预建保留槽
/// （fsmgr 预建 /etc/mtab 占 1——对抗审查实抓后保语义面：用户可用额
/// 不因系统自占用静默收窄）。
pub const FILE_COUNT_MAX: usize = 9;
/// LIST 应答名区帽（9 文件 × 名帽最坏 441B 超单消息——按容纳截断，截断 =
/// 后续文件不列，调用方可见）。只管 v1 的 LIST(4)；目录列目走 READDIR
/// 分页（[`DIR_PAGE_MAX`]），不再截断丢项。
pub const LIST_MAX: usize = 200;
/// READDIR 一页的载荷帽：子名 blob 与类型字节数组的合计上界。应答总长 ≤
/// [`DIR_HDR`] + 本帽 = 247，落在通道 inline 帽 256 内。
pub const DIR_PAGE_MAX: usize = 240;
/// READDIR 成功应答的头长：`[st u8][txid u32][dlen u8][more u8]`。
pub const DIR_HDR: usize = 7;
/// READDIR 一页最多容纳的项数：最省的项是 1 字节名——首项 2 字节载荷（名
/// + 类型），其后每项 3 字节（分隔 NUL + 名 + 类型），2 + 3 × (n − 1) ≤
/// [`DIR_PAGE_MAX`] → n ≤ 80。服务端类型缓冲按它备（`dir_page_min_names`
/// 钉住恰值）。
pub const DIR_PAGE_MAX_CNT: usize = (DIR_PAGE_MAX + 1) / 3;
/// 目录数帽（刀 2：RAM overlay 树全局 Dir 节点计数，服务端执法——文件帽
/// 的目录同族：树深/广度有界，深树 Vec 开销不失控）。C-2 刀 2 起 17 =
/// 16 用户可用 + 1 启动预建保留槽（fsmgr 预建 etc 目录占 1）。
pub const DIR_COUNT_MAX: usize = 17;

/// STAT 应答类型位：文件。
pub const TYPE_FILE: u8 = 0;
/// STAT 应答类型位：目录。
pub const TYPE_DIR: u8 = 1;

/// v2 路径校验：NUL 分段整串。拒：空路径 / 总长超 [`PATH_MAX`] / 空段
/// （前导、尾随、连续 NUL）/ 任一段超 [`NAME_MAX`] / 段数超
/// [`PATH_DEPTH_MAX`]。单段（无 NUL）≤NAME_MAX 与 v1 名同形同规则。
/// （空路径的读面根寻址例外由调用方按 op 分流——本函数不知 op，恒拒空。）
fn path_valid(path: &[u8]) -> bool {
    if path.is_empty() || path.len() > PATH_MAX {
        return false;
    }
    let mut depth = 1usize;
    let mut seg = 0usize;
    let mut seg_start = 0usize;
    for (idx, &b) in path.iter().enumerate() {
        if b == 0 {
            if seg == 0 || seg > NAME_MAX {
                return false; // 空段 / 段超帽（中段在其 NUL 边界判）
            }
            let s = &path[seg_start..idx];
            if s == b"." || s == b".." {
                return false; // 禁止相对目录穿越段
            }
            depth += 1;
            if depth > PATH_DEPTH_MAX {
                return false;
            }
            seg = 0;
            seg_start = idx + 1;
        } else {
            // 禁止段内正斜杠伪装与 ASCII 控制字符
            if b == b'/' || b < 0x20 || b == 0x7F {
                return false;
            }
            seg += 1;
        }
    }
    if seg == 0 || seg > NAME_MAX {
        return false; // 末段非空（尾随 NUL 拒）且不超帽
    }
    let last = &path[seg_start..];
    last != b"." && last != b".."
}

fn put_u32(out: &mut [u8], at: usize, v: u32) {
    out[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn get_u32(m: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([m[at], m[at + 1], m[at + 2], m[at + 3]])
}

/// 公共头 txid 读取（请求/应答共用同偏移 1..5）：消息 <[`HDR`] 字节 →
/// None（截断帧取不出请求号）。两消费面：fsmgr 畸形请求回显（取不出回
/// 0）、berry-fsclient 收侧匹配（他者/迟到应答甄别）。纯偏移读——不判
/// op/st 合法性（判别面归 `parse_request`/`parse_reply_*`）。
pub fn hdr_txid(m: &[u8]) -> Option<u32> {
    (m.len() >= HDR).then(|| get_u32(m, 1))
}

/// 请求编码（PUT）：失败 = 路径坏（空/超帽/空段，[`path_valid`]）或片超
/// [`CHUNK`] 或 out 容量不足——**编不出就拒绝，不截断**（截断的请求是
/// 语义静默错）。`txid` = 请求号（P1-1，client 自增取号；应答原样回显）。
pub fn encode_put(
    out: &mut [u8],
    txid: u32,
    held: u32,
    path: &[u8],
    off: u32,
    data: &[u8],
) -> Option<usize> {
    if !path_valid(path) || data.len() > CHUNK {
        return None;
    }
    // 线形：[op][txid][held][nlen][path][off u32][dlen][data]——held 紧跟
    // 请求号（写事务号，调用者手里攥着的那一个，0 = 没有）。worst =
    // 9 + 1 + 48 + 5 + 192 = 255，仍在通道消息帽 256 内。
    let mut i = WR_HDR + 1 + path.len();
    if i + 5 + data.len() > out.len() {
        return None;
    }
    out[0] = OP_PUT;
    put_u32(out, 1, txid);
    put_u32(out, HDR, held);
    out[WR_HDR] = path.len() as u8;
    out[WR_HDR + 1..i].copy_from_slice(path);
    put_u32(out, i, off);
    i += 4;
    out[i] = data.len() as u8;
    i += 1;
    out[i..i + data.len()].copy_from_slice(data);
    Some(i + data.len())
}

/// 请求编码（TRUNC）。
pub fn encode_trunc(out: &mut [u8], txid: u32, held: u32, path: &[u8], size: u32) -> Option<usize> {
    if !path_valid(path) {
        return None;
    }
    // 线形：[op][txid][held][nlen][path][size u32]（held 同 [`encode_put`]）。
    let i = WR_HDR + 1 + path.len();
    if i + 4 > out.len() {
        return None;
    }
    out[0] = OP_TRUNC;
    put_u32(out, 1, txid);
    put_u32(out, HDR, held);
    out[WR_HDR] = path.len() as u8;
    out[WR_HDR + 1..i].copy_from_slice(path);
    put_u32(out, i, size);
    Some(i + 4)
}

/// 请求编码（GET）。
pub fn encode_get(out: &mut [u8], txid: u32, path: &[u8], off: u32) -> Option<usize> {
    if !path_valid(path) {
        return None;
    }
    let i = HDR + 1 + path.len();
    if i + 4 > out.len() {
        return None;
    }
    out[0] = OP_GET;
    put_u32(out, 1, txid);
    out[HDR] = path.len() as u8;
    out[HDR + 1..i].copy_from_slice(path);
    put_u32(out, i, off);
    Some(i + 4)
}

/// 请求编码（LIST）：out < [`HDR`] → None（恰 5 字节即足——与其余编码器
/// 的 None 拒绝契约对齐，短切片不 panic；P6 A-1 对抗审查实抓）。
pub fn encode_list(out: &mut [u8], txid: u32) -> Option<usize> {
    if out.len() < HDR {
        return None;
    }
    out[0] = OP_LIST;
    put_u32(out, 1, txid);
    Some(HDR)
}

/// v2 路径型 op 的请求编码共用：`[op][txid][nlen][path]` 恰好（无尾随
/// 字段）。`root_ok` = 空路径（nlen=0 → 根寻址）是否合法——**读面**
/// （LOOKUP/STAT 走本函数；READDIR 同属读面但尾随 start，自带编码器
/// [`encode_readdir`]）专属（C-1 刀 5 立法：libc `chdir("/")`/
/// `opendir("/")` 的根定向；服务端 fsmgr 对空 wire 特判根语义）；
/// 写面（MKDIR/UNLINK，及不走本函数的 PUT/TRUNC）拒空不变。
fn encode_path_op(out: &mut [u8], txid: u32, op: u8, path: &[u8], root_ok: bool) -> Option<usize> {
    if path.is_empty() {
        if !root_ok {
            return None;
        }
    } else if !path_valid(path) {
        return None;
    }
    if HDR + 1 + path.len() > out.len() {
        return None;
    }
    out[0] = op;
    put_u32(out, 1, txid);
    out[HDR] = path.len() as u8;
    out[HDR + 1..HDR + 1 + path.len()].copy_from_slice(path);
    Some(HDR + 1 + path.len())
}

/// 请求编码（LOOKUP）。
pub fn encode_lookup(out: &mut [u8], txid: u32, path: &[u8]) -> Option<usize> {
    encode_path_op(out, txid, OP_LOOKUP, path, true)
}

/// 请求编码（MKDIR）。
pub fn encode_mkdir(out: &mut [u8], txid: u32, path: &[u8]) -> Option<usize> {
    encode_path_op(out, txid, OP_MKDIR, path, false)
}

/// 请求编码（UNLINK）。
pub fn encode_unlink(out: &mut [u8], txid: u32, path: &[u8]) -> Option<usize> {
    encode_path_op(out, txid, OP_UNLINK, path, false)
}

/// 请求编码（READDIR）：`[op][txid][nlen][path][start u32]`（GET 的 off
/// 同形；start = 目录内项序，0 = 首页；空路径 = 根寻址）。
pub fn encode_readdir(out: &mut [u8], txid: u32, path: &[u8], start: u32) -> Option<usize> {
    // 空路径 = 根寻址（C-1 刀 5 立法——读面专属）；非空走路径校验。
    if !path.is_empty() && !path_valid(path) {
        return None;
    }
    let i = HDR + 1 + path.len();
    if i + 4 > out.len() {
        return None;
    }
    out[0] = OP_READDIR;
    put_u32(out, 1, txid);
    out[HDR] = path.len() as u8;
    out[HDR + 1..i].copy_from_slice(path);
    put_u32(out, i, start);
    Some(i + 4)
}

/// 请求编码（STAT）。
pub fn encode_stat(out: &mut [u8], txid: u32, path: &[u8]) -> Option<usize> {
    encode_path_op(out, txid, OP_STAT, path, true)
}

/// Independent, dependency-free wire mirror of `berry_manifest::valid_app_id`.
/// svcmgr's host tests compare every byte position against the registry.
/// Require a canonical identity before a private root or lease can be created.
pub fn sandbox_app_id_valid(app_id: &[u8]) -> bool {
    if app_id.is_empty() || app_id.len() > 24 || !app_id[0].is_ascii_alphanumeric() || app_id.ends_with(b".") {
        return false;
    }
    app_id
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// 请求编码（FORK_SANDBOX）：`[op=11][txid u32][id_len u8][app_id bytes]`。
pub fn encode_fork_sandbox(out: &mut [u8], txid: u32, app_id: &[u8]) -> Option<usize> {
    if !sandbox_app_id_valid(app_id) || out.len() < HDR + 1 + app_id.len() {
        return None;
    }
    out[0] = OP_FORK_SANDBOX;
    put_u32(out, 1, txid);
    out[HDR] = app_id.len() as u8;
    out[HDR + 1..HDR + 1 + app_id.len()].copy_from_slice(app_id);
    Some(HDR + 1 + app_id.len())
}

/// 请求编码（RELEASE_SANDBOX，内部 experimental）：
/// `[op=12][request_txid u32][fork_txid u32]`。两个号都必须非零；
/// `request_txid` 只用于定位应答，`fork_txid` 才是要释放的原始租约代数。
pub fn encode_release_sandbox(out: &mut [u8], request_txid: u32, fork_txid: u32) -> Option<usize> {
    if request_txid == 0 || fork_txid == 0 || out.len() < HDR + 4 {
        return None;
    }
    out[0] = OP_RELEASE_SANDBOX;
    put_u32(out, 1, request_txid);
    put_u32(out, HDR, fork_txid);
    Some(HDR + 4)
}

/// 解析后的请求（服务端分派面）。txid 不入枚举——服务端在分派前经
/// [`hdr_txid`] 单独取号（畸形请求也要回显，见 fsmgr）。
#[derive(Debug, PartialEq, Eq)]
pub enum Req<'a> {
    /// 分片写：off 起写入 data（off 超现长 = 零填充扩容，PUT 语义）。
    /// `held` = 调用者手里攥着的写事务号（请求头里紧跟请求号；0 = 没有）。
    Put { path: &'a [u8], off: u32, data: &'a [u8], held: u32 },
    /// 定长（size=0 兼 create）。`held` 同 [`Req::Put`]。
    Trunc { path: &'a [u8], size: u32, held: u32 },
    /// 分片读。
    Get { path: &'a [u8], off: u32 },
    /// 名列（根；分层列目录用 [`Req::Readdir`]）。
    List,
    /// 存在性探询（v2 路径面）。
    Lookup { path: &'a [u8] },
    /// 建目录（父须存在）。
    Mkdir { path: &'a [u8] },
    /// 删文件/空目录。
    Unlink { path: &'a [u8] },
    /// 目录项列的一页（start = 目录内项序；应答见 [`encode_reply_dir`]）。
    Readdir { path: &'a [u8], start: u32 },
    /// 类型 + 尺寸。
    Stat { path: &'a [u8] },
    /// 卷级几何/空闲（无路径参——v1 单 FAT 卷、卷级假定在拓扑层）。
    Statfs,
    /// 为 `$appdata` 应用派生隔离至 `/DATA/<APP_ID>/` 的专属通道。
    ForkSandbox { app_id: &'a [u8] },
    /// 显式撤回 `$appdata` 私端点（内部 experimental；`fork_txid` 是原派生代数）。
    ReleaseSandbox { fork_txid: u32 },
}

/// 请求解析（服务端面）：空/未知 op/头截断（<[`HDR`]）/路径坏（空/超帽/
/// 空段）/字段截断/**尾随字节** → None（调用方回 [`ST_BAD`]——畸形请求
/// 不猜语义；BAD 应答仍经 [`hdr_txid`] 回显取得出的 txid）。
pub fn parse_request(m: &[u8]) -> Option<Req<'_>> {
    let op = *m.first()?;
    if op == OP_LIST {
        return if m.len() == HDR { Some(Req::List) } else { None };
    }
    if op == OP_STATFS {
        // 恰 5 字节（无路径参——尾随字节 = 野值拒，LIST 同门）。
        return if m.len() == HDR { Some(Req::Statfs) } else { None };
    }
    if op == OP_FORK_SANDBOX {
        let id_len = *m.get(HDR)? as usize;
        if m.len() != HDR + 1 + id_len {
            return None;
        }
        let app_id = &m[HDR + 1..];
        return sandbox_app_id_valid(app_id).then_some(Req::ForkSandbox { app_id });
    }
    if op == OP_RELEASE_SANDBOX {
        if m.len() != HDR + 4 {
            return None;
        }
        let fork_txid = get_u32(m, HDR);
        return (fork_txid != 0).then_some(Req::ReleaseSandbox { fork_txid });
    }
    if !(op == OP_PUT || op == OP_TRUNC || op == OP_GET
        || op == OP_LOOKUP || op == OP_MKDIR || op == OP_UNLINK
        || op == OP_READDIR || op == OP_STAT)
    {
        return None;
    }
    // 写面两 op（PUT/TRUNC）在请求号之后多 4 字节 held（写事务号），名长
    // 字节随之后移；其余 op 没有这一段。
    let is_wr = op == OP_PUT || op == OP_TRUNC;
    let wh = if is_wr { 4 } else { 0 };
    let n = *m.get(HDR + wh)? as usize;
    // n 越界（名截断）→ None；n=0 = 根寻址（C-1 刀 5 立法）——读面三
    // op（LOOKUP/READDIR/STAT）白名单放行，写面（PUT/TRUNC/MKDIR/UNLINK）
    // 与 GET 维持 v1 拒面（根不是可定向的写/读对象）。
    let path = m.get(HDR + wh + 1..HDR + wh + 1 + n)?;
    if n == 0 {
        if !(op == OP_LOOKUP || op == OP_READDIR || op == OP_STAT) {
            return None;
        }
    } else if !path_valid(path) {
        return None;
    }
    let i = HDR + wh + 1 + n;
    let held = if is_wr { get_u32(m, HDR) } else { 0 };
    match op {
        OP_PUT => {
            // 长度前置检：off/dlen 字段整体缺席（名完整即止）也须拒——
            // get_u32 直接索引，先检后读（对读探针实锤：PUT 名后零字节曾 panic）。
            if m.len() < i + 5 {
                return None;
            }
            let off = get_u32(m, i);
            let dlen = m[i + 4] as usize;
            let data = m.get(i + 5..i + 5 + dlen)?;
            if i + 5 + dlen != m.len() || dlen > CHUNK {
                return None;
            }
            Some(Req::Put { path, off, data, held })
        }
        OP_TRUNC => {
            if i + 4 != m.len() {
                return None;
            }
            Some(Req::Trunc { path, size: get_u32(m, i), held })
        }
        OP_GET => {
            if i + 4 != m.len() {
                return None;
            }
            Some(Req::Get { path, off: get_u32(m, i) })
        }
        // v2 路径型 op：LOOKUP/MKDIR/UNLINK/STAT 路径后恰消息尾（无尾随
        // 字段）；READDIR 尾随恰 4 字节 start（多一字节 = 尾随字节同拒）。
        OP_LOOKUP => (i == m.len()).then_some(Req::Lookup { path }),
        OP_MKDIR => (i == m.len()).then_some(Req::Mkdir { path }),
        OP_UNLINK => (i == m.len()).then_some(Req::Unlink { path }),
        OP_READDIR => {
            if i + 4 != m.len() {
                return None;
            }
            Some(Req::Readdir { path, start: get_u32(m, i) })
        }
        _ => (i == m.len()).then_some(Req::Stat { path }),
    }
}

/// PUT/TRUNC 应答编码（恰 [`HDR`] 字节：st + 回显 txid）：out < [`HDR`] →
/// None（同 [`encode_list`]——「编不出就拒绝」契约全覆盖，调用方对定长
/// 缓冲 unwrap 即可）。
pub fn encode_reply_status(out: &mut [u8], txid: u32, st: u8) -> Option<usize> {
    if out.len() < HDR {
        return None;
    }
    out[0] = st;
    put_u32(out, 1, txid);
    Some(HDR)
}

/// PUT/TRUNC 应答编码（恰 [`WR_HDR`] 字节：st + 回显 txid + `now`）：
/// `now` = 这次写之后调用者手里攥着的写事务号（0 = 没有；成功与失败
/// 应答都带——失败时只有一种不是 0：主人的旧事务落盘失败、原样保留，他
/// 还攥着它；客户端失败时不看这个字段）。out < [`WR_HDR`] → None（「编不
/// 出就拒绝」）。
pub fn encode_reply_wr(out: &mut [u8], txid: u32, st: u8, now: u32) -> Option<usize> {
    if out.len() < WR_HDR {
        return None;
    }
    out[0] = st;
    put_u32(out, 1, txid);
    put_u32(out, HDR, now);
    Some(WR_HDR)
}

/// PUT/TRUNC 应答解析（客户端面）：恰 [`WR_HDR`] 字节 → `Ok(now)`（st=OK）
/// 或 `Err(st)`；恰 [`HDR`] 字节的**失败**状态面（服务端对畸形请求的
/// 通用 BAD 应答）→ `Err(st)`；恰 [`HDR`] 字节却 st=OK、或别的长度 →
/// None（协议破缺——一次只许一个写事务之后，成功的写应答必带事务号）。
pub fn parse_reply_wr(m: &[u8]) -> Option<Result<u32, u8>> {
    let st = *m.first()?;
    match m.len() {
        WR_HDR => {
            let now = get_u32(m, HDR);
            Some(if st == ST_OK { Ok(now) } else { Err(st) })
        }
        HDR if st != ST_OK => Some(Err(st)),
        _ => None,
    }
}

/// GET 应答数据面。
#[derive(Debug, PartialEq, Eq)]
pub struct GetReply<'a> {
    pub off: u32,
    pub data: &'a [u8],
    /// 服务端还有更多数据（client：off += data.len() 续 GET）。
    pub more: bool,
}

/// GET 应答编码（st=0 面；off 回显请求 off——串行 RPC 下冗余，留作对账位）。
/// txid 同回显（P1-1）。
pub fn encode_reply_get(
    out: &mut [u8],
    txid: u32,
    off: u32,
    data: &[u8],
    more: bool,
) -> Option<usize> {
    if data.len() > CHUNK {
        return None;
    }
    if 11 + data.len() > out.len() {
        return None;
    }
    out[0] = ST_OK;
    put_u32(out, 1, txid);
    put_u32(out, 5, off);
    out[9] = data.len() as u8;
    out[10] = more as u8;
    out[11..11 + data.len()].copy_from_slice(data);
    Some(11 + data.len())
}

/// GET 应答解析：`Ok(GetReply)` / `Err(st)`（服务端拒绝）；畸形 → None
/// （长度不符/截断——客户端按断链处理）。txid 匹配在会话层先经
/// [`hdr_txid`] 完成（ berry-fsclient `rpc`），解析面只管体。
pub fn parse_reply_get(m: &[u8]) -> Option<Result<GetReply<'_>, u8>> {
    let st = *m.first()?;
    if st != ST_OK {
        return if m.len() == HDR { Some(Err(st)) } else { None };
    }
    if m.len() < 11 {
        return None;
    }
    let dlen = m[9] as usize;
    if m.len() != 11 + dlen || dlen > CHUNK {
        return None;
    }
    Some(Ok(GetReply { off: get_u32(m, 5), data: &m[11..], more: m[10] != 0 }))
}

/// LIST 应答编码（st=0 面；names 超单消息容量 → None，服务端先按
/// [`LIST_MAX`] 截断再编码）。
pub fn encode_reply_list(out: &mut [u8], txid: u32, names: &[u8]) -> Option<usize> {
    if names.len() > 255 || 6 + names.len() > out.len() {
        return None;
    }
    out[0] = ST_OK;
    put_u32(out, 1, txid);
    out[5] = names.len() as u8;
    out[6..6 + names.len()].copy_from_slice(names);
    Some(6 + names.len())
}

/// LIST 应答解析：`Ok(names)` / `Err(st)`；畸形 → None。
pub fn parse_reply_list(m: &[u8]) -> Option<Result<&[u8], u8>> {
    let st = *m.first()?;
    if st != ST_OK {
        return if m.len() == HDR { Some(Err(st)) } else { None };
    }
    let dlen = *m.get(5)? as usize;
    if m.len() != 6 + dlen {
        return None;
    }
    Some(Ok(&m[6..]))
}

/// READDIR 一页的装配面（服务端用）：`names` = NUL 连接的子名 blob，`ty` =
/// 每名一字节的类型（[`TYPE_FILE`]/[`TYPE_DIR`]，与 names 同序）。两项
/// 合计以 [`DIR_PAGE_MAX`] 为帽——放不下的项留给下一页（客户端按 more 续取）。
pub struct DirPage<'a> {
    names: &'a mut [u8],
    ty: &'a mut [u8],
    nlen: usize,
    cnt: usize,
}

impl<'a> DirPage<'a> {
    /// 新页。`names` 按 [`DIR_PAGE_MAX`] 字节、`ty` 按 [`DIR_PAGE_MAX_CNT`]
    /// 字节备最合用；给小了按小了算——`push` 放不下即拒，不越界。
    pub fn new(names: &'a mut [u8], ty: &'a mut [u8]) -> Self {
        DirPage { names, ty, nlen: 0, cnt: 0 }
    }

    /// 子名 blob 的有效长（字节数；不含类型数组——载荷 = 本值 + [`Self::count`]）。
    pub fn names_len(&self) -> usize {
        self.nlen
    }

    /// 本页项数（= 类型数组有效长）。
    pub fn count(&self) -> usize {
        self.cnt
    }

    /// 已装入的子名 blob（[`encode_reply_dir`] 的 `names` 实参）。
    pub fn names(&self) -> &[u8] {
        &self.names[..self.nlen]
    }

    /// 已装入的类型数组（[`encode_reply_dir`] 的 `ty` 实参）。
    pub fn types(&self) -> &[u8] {
        &self.ty[..self.cnt]
    }

    /// 追加一项（名 + 类型）。返回 false = 放不下（页已满、名带 NUL 或为
    /// 空——服务端名域不该出现，出现即拒不入页），页不变。调用方据此把
    /// more 置真并**就此停手**：被拒的项是下一页的首项——帽内可能还塞得
    /// 下更短的后续名，跳过它续装就把那一项丢了。
    pub fn push(&mut self, name: &[u8], ty: u8) -> bool {
        let sep = if self.nlen > 0 { 1 } else { 0 }; // 非首项前补分隔 NUL
        let need = sep + name.len() + 1; // 本项载荷：分隔 + 名 + 类型字节
        // 不变量（构造保证）：nlen + cnt ≤ DIR_PAGE_MAX——已装载荷含每个已装
        // 项的类型字节，减法不越界。
        if name.is_empty()
            || name.contains(&0)
            || self.cnt >= self.ty.len()
            || need > DIR_PAGE_MAX - self.nlen - self.cnt
            || sep + name.len() > self.names.len() - self.nlen
        {
            return false;
        }
        let n = self.nlen;
        if sep == 1 {
            self.names[n] = 0;
        }
        self.names[n + sep..n + sep + name.len()].copy_from_slice(name);
        self.ty[self.cnt] = ty;
        self.nlen = n + sep + name.len();
        self.cnt += 1;
        true
    }
}

/// NUL 连接子名 blob 的项数（空 blob = 0）。
pub fn dir_count(names: &[u8]) -> usize {
    if names.is_empty() {
        0
    } else {
        1 + names.iter().filter(|&&b| b == 0).count()
    }
}

/// NUL 连接子名 blob 是否规范形：空 blob，或首项前与末项后无 NUL、项内无
/// 连续 NUL（= 没有空名——项数才与类型数组一一对应）。
fn dir_canonical(names: &[u8]) -> bool {
    names.is_empty()
        || (names.first() != Some(&0)
            && names.last() != Some(&0)
            && !names.windows(2).any(|w| w == [0, 0]))
}

/// READDIR 应答编码（st=0 面）：`[0][txid][dlen u8][more u8][names dlen B]
/// [ty k B]`（见模块头 READDIR 条）。`ty` 须与 `names` 的项数一样长、
/// `names` 须是规范形、类型只许 [`TYPE_FILE`]/[`TYPE_DIR`]、载荷不超
/// [`DIR_PAGE_MAX`]、more=true 时至少一项——任一不合或 out 容量不足 →
/// None（编不出就拒绝：服务端 bug 在编码口炸响，不带着坏页上线）。
pub fn encode_reply_dir(
    out: &mut [u8],
    txid: u32,
    names: &[u8],
    ty: &[u8],
    more: bool,
) -> Option<usize> {
    if names.len() > 255
        || names.len() + ty.len() > DIR_PAGE_MAX
        || ty.len() != dir_count(names)
        || !dir_canonical(names)
        || (more && ty.is_empty())
        || ty.iter().any(|&t| t != TYPE_FILE && t != TYPE_DIR)
        || DIR_HDR + names.len() + ty.len() > out.len()
    {
        return None;
    }
    out[0] = ST_OK;
    put_u32(out, 1, txid);
    out[5] = names.len() as u8;
    out[6] = more as u8;
    out[DIR_HDR..DIR_HDR + names.len()].copy_from_slice(names);
    out[DIR_HDR + names.len()..DIR_HDR + names.len() + ty.len()].copy_from_slice(ty);
    Some(DIR_HDR + names.len() + ty.len())
}

/// READDIR 应答数据面（借用应答缓冲）。
#[derive(Debug, PartialEq, Eq)]
pub struct DirReply<'a> {
    /// 子名 blob（NUL 连接）。
    pub names: &'a [u8],
    /// 每名一字节的类型（与 names 同序；项数 = [`dir_count`]）。
    pub ty: &'a [u8],
    /// 目录里还有后续项（client：start += ty.len() 续 READDIR）。
    pub more: bool,
}

/// READDIR 应答解析：`Ok(DirReply)` / `Err(st)`（服务端拒绝）；畸形 → None
/// （长度不符 / 类型数组与名数不齐 / 名 blob 非规范形 / 未知类型字节 /
/// 空页却报 more——客户端按断链处理，不在空页上空转）。
pub fn parse_reply_dir(m: &[u8]) -> Option<Result<DirReply<'_>, u8>> {
    let st = *m.first()?;
    if st != ST_OK {
        return if m.len() == HDR { Some(Err(st)) } else { None };
    }
    let dlen = *m.get(5)? as usize;
    let names = m.get(DIR_HDR..DIR_HDR + dlen)?;
    let ty = m.get(DIR_HDR + dlen..)?;
    if names.len() + ty.len() > DIR_PAGE_MAX
        || ty.len() != dir_count(names)
        || !dir_canonical(names)
        || (m[6] != 0 && ty.is_empty())
        || ty.iter().any(|&t| t != TYPE_FILE && t != TYPE_DIR)
    {
        return None;
    }
    Some(Ok(DirReply { names, ty, more: m[6] != 0 }))
}

/// STAT 应答编码（st=0 面）：`[0][txid][type u8][size u32]` 恰 10 字节。
pub fn encode_reply_stat(out: &mut [u8], txid: u32, ty: u8, size: u32) -> Option<usize> {
    if out.len() < 10 {
        return None;
    }
    out[0] = ST_OK;
    put_u32(out, 1, txid);
    out[5] = ty;
    put_u32(out, 6, size);
    Some(10)
}

/// STAT 应答解析：`Ok((type, size))` / `Err(st)`（服务端拒绝）；畸形 →
/// None（长度不符——客户端按断链处理）。
pub fn parse_reply_stat(m: &[u8]) -> Option<Result<(u8, u32), u8>> {
    let st = *m.first()?;
    if st != ST_OK {
        return if m.len() == HDR { Some(Err(st)) } else { None };
    }
    if m.len() != 10 {
        return None;
    }
    Some(Ok((m[5], get_u32(m, 6))))
}

/// STATFS 应答 st=0 面的卷级真值字段（全 u32 LE；df/statfs 的原料——
/// 服务端从 BPB + FAT 扫描填充，客户端整形进 libc statfs 布局）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Statfs {
    /// 卷总扇区（BPB total 16/32 位合成）。
    pub total_sectors: u32,
    /// 每簇扇区。
    pub spc: u32,
    /// 数据区簇数（BPB 派生）。
    pub cluster_count: u32,
    /// 空闲簇数（FAT 扫描真值——非几何推导）。
    pub free_clusters: u32,
    /// 每扇区字节。
    pub sector_sz: u32,
}

/// STATFS 应答总长：公共头 + 五 u32（恰 25 字节——parse 长度执法的锚，
/// 「帽常量双侧同步义务」的服务端/客户端共用位）。
pub const STATFS_REPLY_LEN: usize = HDR + 4 * 5;

/// 请求编码（STATFS）：恰 [`HDR`] 字节（无路径参——v1 单 FAT 卷、卷级；
/// LIST 同形）。out < [`HDR`] → None（None 拒绝契约对齐）。
pub fn encode_statfs(out: &mut [u8], txid: u32) -> Option<usize> {
    if out.len() < HDR {
        return None;
    }
    out[0] = OP_STATFS;
    put_u32(out, 1, txid);
    Some(HDR)
}

/// STATFS 应答编码（st=0 面）：`[0][txid][total][spc][cluster_count][free]
/// [sector_sz]` 五 u32 LE 恰 [`STATFS_REPLY_LEN`] 字节。
pub fn encode_reply_statfs(out: &mut [u8], txid: u32, s: &Statfs) -> Option<usize> {
    if out.len() < STATFS_REPLY_LEN {
        return None;
    }
    out[0] = ST_OK;
    put_u32(out, 1, txid);
    put_u32(out, 5, s.total_sectors);
    put_u32(out, 9, s.spc);
    put_u32(out, 13, s.cluster_count);
    put_u32(out, 17, s.free_clusters);
    put_u32(out, 21, s.sector_sz);
    Some(STATFS_REPLY_LEN)
}

/// STATFS 应答解析：`Ok(Statfs)` / `Err(st)`（服务端拒绝——无卷面语义
/// 复用 [`ST_NOENT`]）；畸形 → None（长度不符——客户端按断链处理）。
pub fn parse_reply_statfs(m: &[u8]) -> Option<Result<Statfs, u8>> {
    let st = *m.first()?;
    if st != ST_OK {
        return if m.len() == HDR { Some(Err(st)) } else { None };
    }
    if m.len() != STATFS_REPLY_LEN {
        return None;
    }
    Some(Ok(Statfs {
        total_sectors: get_u32(m, 5),
        spc: get_u32(m, 9),
        cluster_count: get_u32(m, 13),
        free_clusters: get_u32(m, 17),
        sector_sz: get_u32(m, 21),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试 txid 定值（非零非平凡——线形/回显钉板用；真发号器在
    /// berry-fsclient rpc，此处只验协议面透传）。
    const T: u32 = 0xA1_B2_C3_D4;

    fn round_put(name: &[u8], off: u32, data: &[u8]) {
        let mut b = [0u8; 256];
        let n = encode_put(&mut b, T, 0, name, off, data).unwrap();
        assert_eq!(hdr_txid(&b[..n]), Some(T)); // txid 落位于请求头
        assert_eq!(
            parse_request(&b[..n]),
            Some(Req::Put { path: name, off, data, held: 0 })
        );
    }

    #[test]
    fn put_roundtrip() {
        round_put(b"a.bin", 0, b"hello");
        round_put(b"f", u32::MAX, &[]); // 空片合法（off 前伸）
    }

    #[test]
    fn put_data_cap_matches_encode_put_frame_limit() {
        assert_eq!(PUT_OVERHEAD, 15);
        // 单段名满帽（48）及 49 字节路径：仍可整片装满 CHUNK (192)。
        assert_eq!(put_data_cap(256, 1), CHUNK);
        assert_eq!(put_data_cap(256, NAME_MAX), CHUNK);
        assert_eq!(put_data_cap(256, 49), CHUNK);
        // 路径到 50 字节起，通道 256 帽内必须缩片；最长合法路径 PATH_MAX (128) 恰容 113 字节。
        assert_eq!(put_data_cap(256, 50), 191);
        assert_eq!(put_data_cap(256, PATH_MAX), 113);
        assert_eq!(put_data_cap(256, 241), 0);
        assert_eq!(put_data_cap(10, 1), 0);
        // 对 1..=PATH_MAX 全部合法多段路径：cap 字节必编得进 256 字节缓冲，且 cap + 1 必编不进。
        let mut long = Vec::new();
        while long.len() < PATH_MAX {
            if !long.is_empty() {
                long.push(0);
            }
            let seg = core::cmp::min(NAME_MAX, PATH_MAX - long.len());
            long.extend(core::iter::repeat(b'a').take(seg));
        }
        assert_eq!(long.len(), PATH_MAX);
        let mut b = [0u8; 256];
        for cut in 1..=PATH_MAX {
            let path = &long[..cut];
            if path.last() == Some(&0) {
                continue;
            }
            let cap = put_data_cap(256, path.len());
            assert!(cap > 0, "合法路径长 {cut} 的单帧容量须大于 0");
            let n = encode_put(&mut b, T, 7, path, 123, &vec![0x5Au8; cap])
                .expect("按 put_data_cap 切片必编得进 256 字节缓冲");
            assert!(n <= 256);
            assert_eq!(
                parse_request(&b[..n]),
                Some(Req::Put { path, off: 123, data: &vec![0x5Au8; cap][..], held: 7 })
            );
            // 再多 1 字节必放不下（不是被 CHUNK 截就是被 256 缓冲截）。
            assert_eq!(encode_put(&mut b, T, 7, path, 123, &vec![0x5Au8; cap + 1]), None);
        }
    }

    #[test]
    fn staging_capacity_steps_without_doubling() {
        // 大文件刀（2026-12-03）：协议帽 1 MiB；步长 64 KiB 整步向上取整、不缩、不翻倍。
        assert_eq!(FILE_SIZE_MAX, 1024 * 1024);
        assert_eq!(staging_capacity(0, 0), 0);
        assert_eq!(staging_capacity(0, 192), STAGING_STEP);
        assert_eq!(staging_capacity(STAGING_STEP, 192), STAGING_STEP, "装得下不缩");
        assert_eq!(staging_capacity(STAGING_STEP, STAGING_STEP + 1), 2 * STAGING_STEP);
        assert_eq!(staging_capacity(STAGING_STEP, STAGING_STEP), STAGING_STEP, "恰满不扩");
        // 1 MiB 文件：稳态容量恰 1 MiB（倍增会是 1.5 MiB）；超帽夹到帽。
        assert_eq!(staging_capacity(15 * STAGING_STEP, FILE_SIZE_MAX), FILE_SIZE_MAX);
        assert_eq!(staging_capacity(0, FILE_SIZE_MAX + 1), FILE_SIZE_MAX);
        // 单调：容量不随需要变小。
        assert_eq!(staging_capacity(3 * STAGING_STEP, 5), 3 * STAGING_STEP);
    }

    #[test]
    fn put_full_chunk() {
        let data = [0x5a; CHUNK];
        round_put(b"full.bin", 192, &data); // 满片边界
    }

    #[test]
    fn put_caps_rejected() {
        let mut b = [0u8; 256];
        let long = [b'x'; NAME_MAX + 1];
        assert_eq!(encode_put(&mut b, T, 0, &long, 0, b""), None); // 名超帽
        assert_eq!(encode_put(&mut b, T, 0, b"", 0, b""), None); // 名空
        let big = [0u8; CHUNK + 1];
        assert_eq!(encode_put(&mut b, T, 0, b"a", 0, &big), None); // 片超帽
    }

    #[test]
    fn out_too_small() {
        let mut tiny = [0u8; 4];
        assert_eq!(encode_put(&mut tiny, T, 0, b"abcdefgh", 0, b""), None);
        assert_eq!(encode_trunc(&mut tiny, T, 0, b"abcdefgh", 0), None);
        assert_eq!(encode_reply_wr(&mut tiny, T, ST_OK, 0), None); // 写应答头 9 字节
        let mut wr = [0u8; WR_HDR - 1];
        assert_eq!(encode_reply_wr(&mut wr, T, ST_OK, 0), None);
        assert_eq!(encode_get(&mut tiny, T, b"abcdefgh", 0), None);
        // 公共头（5B）都容不下的 out：恰头长的编码器也拒。
        let mut nohdr = [0u8; HDR - 1];
        assert_eq!(encode_list(&mut nohdr, T), None);
        assert_eq!(encode_statfs(&mut nohdr, T), None);
        assert_eq!(encode_reply_status(&mut nohdr, T, ST_OK), None);
    }

    #[test]
    fn trunc_roundtrip() {
        let mut b = [0u8; 256];
        let n = encode_trunc(&mut b, T, 0, b"h.hex", 2156).unwrap();
        assert_eq!(
            parse_request(&b[..n]),
            Some(Req::Trunc { path: b"h.hex", size: 2156, held: 0 })
        );
        let n = encode_trunc(&mut b, T, 0, b"empty", 0).unwrap();
        assert_eq!(
            parse_request(&b[..n]),
            Some(Req::Trunc { path: b"empty", size: 0, held: 0 })
        );
    }

    #[test]
    fn wr_held_roundtrip_and_wire() {
        // 写请求的事务号紧跟请求号（小端）：往返保真，线形逐字节钉板。
        let mut b = [0u8; 256];
        for held in [0u32, 1, 0x7F_FF_FF_FF, u32::MAX] {
            let n = encode_put(&mut b, T, held, b"a.bin", 0, b"hi").unwrap();
            assert_eq!(parse_request(&b[..n]), Some(Req::Put { path: b"a.bin", off: 0, data: b"hi", held }));
            assert_eq!(&b[HDR..WR_HDR], &held.to_le_bytes());
            let n = encode_trunc(&mut b, T, held, b"a.bin", 4).unwrap();
            assert_eq!(parse_request(&b[..n]), Some(Req::Trunc { path: b"a.bin", size: 4, held }));
            assert_eq!(&b[HDR..WR_HDR], &held.to_le_bytes());
        }
        // held 截断（请求号之后不足 4 字节）→ 拒；读面 op 不受影响。
        let t = T.to_le_bytes();
        assert_eq!(parse_request(&[OP_PUT, t[0], t[1], t[2], t[3], 0]), None);
        assert_eq!(parse_request(&[OP_TRUNC, t[0], t[1], t[2], t[3], 0, 0, 0]), None);
        assert_eq!(parse_request(&[OP_GET, t[0], t[1], t[2], t[3], 1, b'a', 0, 0, 0, 0]).is_some(), true);
        // worst 请求（名 48 + 满片）= 255 字节，编得出去。
        let mut b = [0u8; 255];
        assert_eq!(encode_put(&mut b, T, 1, &[b'n'; NAME_MAX], 0, &[b'x'; CHUNK]), Some(255));
    }

    #[test]
    fn wr_reply_roundtrip_and_shapes() {
        let mut b = [0u8; WR_HDR];
        assert_eq!(encode_reply_wr(&mut b, T, ST_OK, 42), Some(WR_HDR));
        assert_eq!(parse_reply_wr(&b), Some(Ok(42)));
        let mut m = vec![ST_OK];
        m.extend_from_slice(&T.to_le_bytes());
        m.extend_from_slice(&42u32.to_le_bytes());
        assert_eq!(&b[..], &m[..]); // 线形钉板：[st][txid LE][now LE]
        assert_eq!(encode_reply_wr(&mut b, T, ST_BUSY, 0), Some(WR_HDR));
        assert_eq!(parse_reply_wr(&b), Some(Err(ST_BUSY)));
        // 5 字节的失败状态面（畸形请求的通用 BAD 应答）照收；5 字节却
        // st=OK、或别的长度 → 协议破缺。
        let mut b = [0u8; HDR];
        encode_reply_status(&mut b, T, ST_BAD);
        assert_eq!(parse_reply_wr(&b), Some(Err(ST_BAD)));
        encode_reply_status(&mut b, T, ST_OK);
        assert_eq!(parse_reply_wr(&b), None);
        assert_eq!(parse_reply_wr(&[]), None);
        assert_eq!(parse_reply_wr(&[ST_OK; WR_HDR + 1]), None);
        assert_eq!(parse_reply_wr(&[ST_OK; WR_HDR - 1]), None);
    }

    #[test]
    fn get_roundtrip() {
        let mut b = [0u8; 256];
        let n = encode_get(&mut b, T, b"t.bin", 384).unwrap();
        assert_eq!(parse_request(&b[..n]), Some(Req::Get { path: b"t.bin", off: 384 }));
    }

    #[test]
    fn list_roundtrip() {
        let mut b = [0u8; 256];
        let n = encode_list(&mut b, T).unwrap();
        assert_eq!(n, HDR);
        let mut m = vec![OP_LIST];
        m.extend_from_slice(&T.to_le_bytes());
        assert_eq!(&b[..n], &m[..]); // 线形钉板：[op][txid LE] 恰 5 字节
        assert_eq!(parse_request(&b[..n]), Some(Req::List));
    }

    #[test]
    fn request_malformed() {
        let t = T.to_le_bytes();
        assert_eq!(parse_request(b""), None); // 空
        assert_eq!(parse_request(b"\x0c"), None); // RELEASE_SANDBOX 头截断
        assert_eq!(parse_request(b"\x0c\x00\x00\x00\x00"), None); // 缺 fork_txid
        assert_eq!(parse_request(b"\x0c\x01\x00\x00\x00\x00\x00\x00\x00"), None); // 零 fork_txid
        assert_eq!(parse_request(b"\x0b\x00\x00\x00\x00"), None); // FORK_SANDBOX 缺 id_len
        assert_eq!(parse_request(b"\x05"), None); // LOOKUP 头截断（txid 缺）
        assert_eq!(parse_request(&[OP_LOOKUP, t[0], t[1], t[2], t[3]]), None); // 头完整缺 nlen
        assert_eq!(parse_request(b"\x01"), None); // 缺头
        assert_eq!(
            parse_request(&[OP_PUT, t[0], t[1], t[2], t[3], 0, 0, 0, 0, 3, b'a', b'b']),
            None
        ); // 名截断
        assert_eq!(
            parse_request(&[OP_PUT, t[0], t[1], t[2], t[3], 0, 0, 0, 0, 2, b'a', b'b']),
            None
        ); // 名完整但字段零字节（panic 探针实锤后补）
        assert_eq!(
            parse_request(&[OP_PUT, t[0], t[1], t[2], t[3], 0, 0, 0, 0, 1, b'a', 0, 0, 0]),
            None
        ); // off 4 字节缺 1
        assert_eq!(parse_request(&[OP_PUT, t[0], t[1], t[2], t[3], 0, 0, 0, 0, 0]), None); // 名空（nlen=0）
        assert_eq!(parse_request(&[OP_LIST, t[0], t[1], t[2], t[3], 0]), None); // LIST 尾随字节
        assert_eq!(
            parse_request(&[OP_GET, t[0], t[1], t[2], t[3], 2, b'a', b'b', 1]),
            None
        ); // GET off 截断
        assert_eq!(
            parse_request(&[OP_GET, t[0], t[1], t[2], t[3], 2, b'a', b'b', 1, 2, 3, 4, 5]),
            None
        ); // GET 尾随字节
        let long = [b'n'; NAME_MAX + 1];
        let mut m = vec![OP_PUT];
        m.extend_from_slice(&t);
        m.extend_from_slice(&0u32.to_le_bytes()); // held
        m.push(long.len() as u8);
        m.extend_from_slice(&long);
        m.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(parse_request(&m), None); // 名超帽
        assert_eq!(
            parse_request(&[OP_TRUNC, t[0], t[1], t[2], t[3], 0, 0, 0, 0, 1, b'a', 0, 0, 0, 0, 0]),
            None
        ); // TRUNC 尾随
        assert_eq!(
            parse_request(&[OP_PUT, t[0], t[1], t[2], t[3], 0, 0, 0, 0, 1, b'a', 0, 0, 0, 0, 2, b'x', b'y', 0]),
            None
        ); // PUT 尾随
    }

    #[test]
    fn put_dlen_mismatch() {
        let t = T.to_le_bytes();
        // dlen 声 3 实给 2（与消息总长不符）→ 拒。
        let m = [OP_PUT, t[0], t[1], t[2], t[3], 0, 0, 0, 0, 1, b'a', 0, 0, 0, 0, 3, b'x', b'y'];
        assert_eq!(parse_request(&m), None);
        // dlen 超 CHUNK → 拒。
        let mut m = vec![OP_PUT];
        m.extend_from_slice(&t);
        m.extend_from_slice(&0u32.to_le_bytes()); // held
        m.extend_from_slice(&[1, b'a']);
        m.extend_from_slice(&0u32.to_le_bytes());
        m.push(CHUNK as u8 + 1);
        m.resize(WR_HDR + 1 + 1 + 4 + 1 + CHUNK + 1, 0);
        assert_eq!(parse_request(&m), None);
    }

    #[test]
    fn reply_status_roundtrip() {
        let mut b = [0u8; 8];
        assert_eq!(encode_reply_status(&mut b, T, ST_OK), Some(HDR));
        let mut m = vec![ST_OK];
        m.extend_from_slice(&T.to_le_bytes());
        assert_eq!(&b[..HDR], &m[..]); // [st][txid LE] 恰 5 字节
        assert_eq!(encode_reply_status(&mut b, T, ST_FULL), Some(HDR));
        assert_eq!(b[0], ST_FULL);
    }

    #[test]
    fn reply_get_roundtrip() {
        let mut b = [0u8; 256];
        let data = b"0123456789abcdef";
        let n = encode_reply_get(&mut b, T, 192, data, true).unwrap();
        assert_eq!(hdr_txid(&b[..n]), Some(T));
        match parse_reply_get(&b[..n]).unwrap() {
            Ok(g) => {
                assert_eq!(g.off, 192);
                assert_eq!(g.data, data);
                assert!(g.more);
            }
            Err(_) => panic!("expected ok"),
        }
        // 尾片：more=0 + 空片合法（文件尾/空文件面）。
        let n = encode_reply_get(&mut b, T, 0, &[], false).unwrap();
        match parse_reply_get(&b[..n]).unwrap() {
            Ok(g) => {
                assert_eq!(g.data, &[] as &[u8]);
                assert!(!g.more);
            }
            Err(_) => panic!("expected ok"),
        }
        // 错误应答：[st][txid] 恰 5 字节。
        let n = encode_reply_status(&mut b, T, ST_NOENT).unwrap();
        assert_eq!(parse_reply_get(&b[..n]), Some(Err(ST_NOENT)));
    }

    #[test]
    fn reply_get_malformed() {
        assert_eq!(parse_reply_get(b""), None);
        assert_eq!(parse_reply_get(b"\x00\x01"), None); // 头截断
        assert_eq!(parse_reply_get(b"\x01\x00"), None); // 错误应答带尾随
        let mut b = [0u8; 256];
        let n = encode_reply_get(&mut b, T, 0, b"abc", false).unwrap();
        // dlen 声 3 实截 2。
        let mut bad = b[..n].to_vec();
        bad.truncate(n - 1);
        assert_eq!(parse_reply_get(&bad), None);
        // dlen 超 CHUNK。
        let mut m = vec![ST_OK];
        m.extend_from_slice(&T.to_le_bytes());
        m.extend_from_slice(&0u32.to_le_bytes()); // off
        m.push(CHUNK as u8 + 1); // dlen
        m.push(0); // more
        m.resize(11 + CHUNK + 1, 0);
        assert_eq!(parse_reply_get(&m), None);
    }

    #[test]
    fn reply_list_roundtrip() {
        let mut b = [0u8; 256];
        let names = b"a.bin h.hex t.bin";
        let n = encode_reply_list(&mut b, T, names).unwrap();
        assert_eq!(hdr_txid(&b[..n]), Some(T));
        assert_eq!(parse_reply_list(&b[..n]), Some(Ok(names.as_slice())));
        // 空名列合法（无文件）。
        let n = encode_reply_list(&mut b, T, b"").unwrap();
        assert_eq!(parse_reply_list(&b[..n]), Some(Ok(&[] as &[u8])));
        // 错误应答。
        let n = encode_reply_status(&mut b, T, ST_BAD).unwrap();
        assert_eq!(parse_reply_list(&b[..n]), Some(Err(ST_BAD)));
        // dlen 与总长不符。
        assert_eq!(parse_reply_list(&[0u8, 0, 0, 0, 0, 3, b'a', b'b']), None);
        // 错误应答带尾随字节（补盲区：错误面只测过恰 5 字节形态）。
        assert_eq!(parse_reply_list(b"\x01\x00"), None);
    }

    #[test]
    fn encode_reply_caps() {
        let mut b = [0u8; 256];
        let big = [0u8; CHUNK + 1];
        assert_eq!(encode_reply_get(&mut b, T, 0, &big, false), None); // 片超帽
        let names = [b'n'; 256];
        assert_eq!(encode_reply_list(&mut b, T, &names), None); // 超 dlen u8
    }

    #[test]
    fn out_exact_fit() {
        // out 恰好等于所需容量：`>` 判定下贴合应通过——容量门回归成 `>=`
        // 时本测显形（此前只测过小侧，P6 A-1 对抗审查补盲区）。
        let mut b = [0u8; WR_HDR + 1 + 5 + 4]; // trunc "h.hex"：恰 19（含 4 字节 held）
        assert_eq!(encode_trunc(&mut b, T, 7, b"h.hex", 7), Some(19));
        let mut b = [0u8; WR_HDR + 1 + 1 + 4 + 1 + 2]; // put "a"+"hi"：恰 18
        assert_eq!(encode_put(&mut b, T, 7, b"a", 0, b"hi"), Some(18));
        let mut b = [0u8; WR_HDR]; // reply_wr：恰 9
        assert_eq!(encode_reply_wr(&mut b, T, ST_OK, 7), Some(9));
        let mut b = [0u8; WR_HDR - 1]; // 差一
        assert_eq!(encode_reply_wr(&mut b, T, ST_OK, 7), None);
        let mut b = [0u8; 11 + 3]; // reply_get "abc"：恰 14
        assert_eq!(encode_reply_get(&mut b, T, 0, b"abc", false), Some(14));
        let mut b = [0u8; 6 + 3]; // reply_list "abc"：恰 9
        assert_eq!(encode_reply_list(&mut b, T, b"abc"), Some(9));
        let mut b = [0u8; HDR]; // list：恰 5
        assert_eq!(encode_list(&mut b, T), Some(5));
        let mut b = [0u8; HDR]; // reply_status：恰 5
        assert_eq!(encode_reply_status(&mut b, T, ST_OK), Some(5));
        let mut b = [0u8; DIR_HDR + 4 + 2]; // reply_dir "a\0bb" + 两类型：恰 13
        assert_eq!(encode_reply_dir(&mut b, T, b"a\0bb", &[TYPE_DIR, TYPE_FILE], true), Some(13));
        let mut b = [0u8; DIR_HDR + 4 + 1]; // 差一
        assert_eq!(encode_reply_dir(&mut b, T, b"a\0bb", &[TYPE_DIR, TYPE_FILE], true), None);
        let mut b = [0u8; DIR_HDR]; // reply_dir 空页（空目录）：恰 7
        assert_eq!(encode_reply_dir(&mut b, T, b"", &[], false), Some(7));
        let mut b = [0u8; HDR + 1 + 3]; // lookup "a\0b"：恰 9
        assert_eq!(encode_lookup(&mut b, T, b"a\0b"), Some(9));
        let mut b = [0u8; 10]; // reply_stat：恰 10
        assert_eq!(encode_reply_stat(&mut b, T, TYPE_FILE, 1), Some(10));
        let mut b = [0u8; HDR]; // statfs：恰 5
        assert_eq!(encode_statfs(&mut b, T), Some(5));
        let mut b = [0u8; STATFS_REPLY_LEN]; // reply_statfs：恰 25
        assert_eq!(
            encode_reply_statfs(&mut b, T, &zero_statfs()),
            Some(STATFS_REPLY_LEN)
        );
    }

    #[test]
    fn out_empty_rejected() {
        // 空 out：全部编码器一律 None（encode_list/encode_reply_status 契约
        // 对齐后可测——空切片曾直接 panic，P6 A-1 对抗审查实抓）。
        assert_eq!(encode_list(&mut [], T), None);
        assert_eq!(encode_reply_status(&mut [], T, ST_OK), None);
        assert_eq!(encode_put(&mut [], T, 0, b"a", 0, b""), None);
        assert_eq!(encode_trunc(&mut [], T, 0, b"a", 0), None);
        assert_eq!(encode_reply_wr(&mut [], T, ST_OK, 0), None);
        assert_eq!(encode_get(&mut [], T, b"a", 0), None);
        assert_eq!(encode_lookup(&mut [], T, b"a"), None);
        assert_eq!(encode_mkdir(&mut [], T, b"a"), None);
        assert_eq!(encode_unlink(&mut [], T, b"a"), None);
        assert_eq!(encode_readdir(&mut [], T, b"a", 0), None);
        assert_eq!(encode_reply_dir(&mut [], T, b"a", &[TYPE_FILE], false), None);
        assert_eq!(encode_stat(&mut [], T, b"a"), None);
        assert_eq!(encode_reply_stat(&mut [], T, TYPE_FILE, 0), None);
        assert_eq!(encode_statfs(&mut [], T), None);
        assert_eq!(encode_reply_statfs(&mut [], T, &zero_statfs()), None);
    }

    #[test]
    fn reply_get_more_wildcard() {
        // more 位野值（非 0/1，如 2）：解析面 `m[10] != 0` 判真（宽容面）。
        let mut m = vec![ST_OK];
        m.extend_from_slice(&T.to_le_bytes());
        m.extend_from_slice(&0u32.to_le_bytes()); // off
        m.extend_from_slice(&[1, 2, b'x']); // dlen=1, more=2（野值）, data
        let g = parse_reply_get(&m).unwrap().unwrap();
        assert!(g.more);
        assert_eq!(g.data, b"x");
    }

    #[test]
    fn wire_name_exact_max() {
        // 线上形态 nlen==NAME_MAX 恰满：接受路径（此前只测过 49 拒绝侧）。
        let name = [b'n'; NAME_MAX];
        let mut m = vec![OP_GET];
        m.extend_from_slice(&T.to_le_bytes());
        m.push(NAME_MAX as u8);
        m.extend_from_slice(&name);
        m.extend_from_slice(&7u32.to_le_bytes());
        assert_eq!(
            parse_request(&m),
            Some(Req::Get { path: name.as_slice(), off: 7 })
        );
        // encode 侧同名恰满 roundtrip。
        let mut b = [0u8; 256];
        let n = encode_get(&mut b, T, &name, 7).unwrap();
        assert_eq!(
            parse_request(&b[..n]),
            Some(Req::Get { path: name.as_slice(), off: 7 })
        );
    }

    // ---- v2 路径面（C-0 刀 1）----

    fn path_8seg() -> Vec<u8> {
        // 深度恰 8（PATH_DEPTH_MAX）：s1\0s2\0…\0s8。
        let segs: [&[u8]; PATH_DEPTH_MAX] =
            [b"s1", b"s2", b"s3", b"s4", b"s5", b"s6", b"s7", b"s8"];
        segs.join(&0u8)
    }

    #[test]
    fn path_ops_roundtrip() {
        let mut b = [0u8; 256];
        let p = b"d\0sub\0f.bin";
        let n = encode_lookup(&mut b, T, p).unwrap();
        assert_eq!(parse_request(&b[..n]), Some(Req::Lookup { path: p }));
        let n = encode_mkdir(&mut b, T, b"d").unwrap();
        assert_eq!(parse_request(&b[..n]), Some(Req::Mkdir { path: b"d" }));
        let n = encode_unlink(&mut b, T, p).unwrap();
        assert_eq!(parse_request(&b[..n]), Some(Req::Unlink { path: p }));
        let n = encode_readdir(&mut b, T, b"d\0sub", 0).unwrap();
        assert_eq!(parse_request(&b[..n]), Some(Req::Readdir { path: b"d\0sub", start: 0 }));
        let n = encode_readdir(&mut b, T, b"d\0sub", 0x0102_0304).unwrap();
        assert_eq!(
            parse_request(&b[..n]),
            Some(Req::Readdir { path: b"d\0sub", start: 0x0102_0304 })
        );
        let n = encode_stat(&mut b, T, p).unwrap();
        assert_eq!(parse_request(&b[..n]), Some(Req::Stat { path: p }));
        // 深度恰 8 边界成立（LOOKUP 与带 start 的 READDIR 各验一次）。
        let deep = path_8seg();
        let n = encode_lookup(&mut b, T, &deep).unwrap();
        assert_eq!(parse_request(&b[..n]), Some(Req::Lookup { path: deep.as_slice() }));
        let n = encode_readdir(&mut b, T, &deep, 7).unwrap();
        assert_eq!(parse_request(&b[..n]), Some(Req::Readdir { path: deep.as_slice(), start: 7 }));
    }

    #[test]
    fn path_depth_rejected() {
        let mut b = [0u8; 256];
        let mut deep9 = path_8seg();
        deep9.extend_from_slice(b"\0s9"); // 9 段
        assert_eq!(encode_lookup(&mut b, T, &deep9), None);
        // 线面伪造同拒：parse 侧 path_valid 同门。
        let mut m = vec![OP_STAT];
        m.extend_from_slice(&T.to_le_bytes());
        m.push(deep9.len() as u8);
        m.extend_from_slice(&deep9);
        assert_eq!(parse_request(&m), None);
    }

    #[test]
    fn path_len_boundary() {
        let mut b = [0u8; 256];
        // 总长恰 128 = PATH_MAX：48 + NUL + 48 + NUL + 30（段帽内三段）。
        let mut p: Vec<u8> = Vec::new();
        p.extend_from_slice(&[b'x'; NAME_MAX]);
        p.push(0);
        p.extend_from_slice(&[b'y'; NAME_MAX]);
        p.push(0);
        p.extend_from_slice(&[b'z'; 30]);
        assert_eq!(p.len(), PATH_MAX);
        let n = encode_mkdir(&mut b, T, &p).unwrap();
        assert_eq!(parse_request(&b[..n]), Some(Req::Mkdir { path: p.as_slice() }));
        // 超 1 字节 → 拒。
        p.push(b'w');
        assert_eq!(p.len(), PATH_MAX + 1);
        assert_eq!(encode_mkdir(&mut b, T, &p), None);
    }

    #[test]
    fn path_empty_segment_rejected() {
        let mut b = [0u8; 256];
        // 空路径在 LOOKUP = 根寻址（刀 5 立法）——非空串的空段拒面照旧。
        assert_eq!(encode_lookup(&mut b, T, b"\0a"), None); // 前导 NUL（首段空）
        assert_eq!(encode_lookup(&mut b, T, b"a\0"), None); // 尾随 NUL（末段空）
        assert_eq!(encode_lookup(&mut b, T, b"a\0\0b"), None); // 连续 NUL（中间空段）
    }

    #[test]
    fn root_wire_read_ops_only() {
        // 空 wire（nlen=0）= 根寻址（C-1 刀 5 立法）：读面三 op 专属——
        // encode 放行 `[op][txid][0]` 恰 6 字节 + parse 白名单对偶 roundtrip；
        // 写面（MKDIR/UNLINK）与 GET/PUT/TRUNC 拒空钉死（根不可建/删/写，
        // 也不是文件读定向）。
        let mut b = [0u8; 256];
        let mut wire = vec![0u8]; // op 占位（循环内覆写）
        wire.extend_from_slice(&T.to_le_bytes());
        wire.push(0); // nlen=0（根寻址）
        for (enc, op, want) in [
            (encode_lookup as fn(&mut [u8], u32, &[u8]) -> Option<usize>, OP_LOOKUP, Req::Lookup { path: b"" }),
            (encode_stat as fn(&mut [u8], u32, &[u8]) -> Option<usize>, OP_STAT, Req::Stat { path: b"" }),
        ] {
            assert_eq!(enc(&mut b, T, b""), Some(HDR + 1));
            wire[0] = op;
            assert_eq!(&b[..HDR + 1], &wire[..]);
            assert_eq!(parse_request(&b[..HDR + 1]), Some(want));
        }
        // READDIR 根寻址同属读面：空 wire + start（`[op][txid][0][start u32]`
        // 恰 10 字节；缺 start = 截断帧，拒）。
        assert_eq!(encode_readdir(&mut b, T, b"", 5), Some(HDR + 1 + 4));
        wire[0] = OP_READDIR;
        wire.extend_from_slice(&5u32.to_le_bytes());
        assert_eq!(&b[..wire.len()], &wire[..]);
        assert_eq!(parse_request(&b[..wire.len()]), Some(Req::Readdir { path: b"", start: 5 }));
        assert_eq!(parse_request(&b[..HDR + 1]), None, "根 READDIR 缺 start");
        assert_eq!(encode_mkdir(&mut b, T, b""), None);
        assert_eq!(encode_unlink(&mut b, T, b""), None);
        // 线面伪造同拒：parse 白名单不含写面/GET（GET 恰形也拒——n=0
        // 先于尾随字段校验执行）。
        let t = T.to_le_bytes();
        assert_eq!(parse_request(&[OP_MKDIR, t[0], t[1], t[2], t[3], 0]), None);
        assert_eq!(parse_request(&[OP_UNLINK, t[0], t[1], t[2], t[3], 0]), None);
        assert_eq!(parse_request(&[OP_GET, t[0], t[1], t[2], t[3], 0, 0, 0, 0, 0]), None);
        assert_eq!(
            parse_request(&[OP_TRUNC, t[0], t[1], t[2], t[3], 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            None
        );
    }

    #[test]
    fn path_segment_over_name_max() {
        let mut b = [0u8; 256];
        // 单段 49：v1 同拒面回归（n > NAME_MAX 旧规则的单段等价）。
        assert_eq!(encode_get(&mut b, T, &[b'a'; NAME_MAX + 1], 0), None);
        // 中段 49（总长 ≤ PATH_MAX）：段帽仍拒——PATH_MAX 不放宽段帽。
        let mut mid: Vec<u8> = vec![b'a'; NAME_MAX + 1];
        mid.push(0);
        mid.extend_from_slice(b"tail");
        assert!(mid.len() <= PATH_MAX);
        assert_eq!(encode_lookup(&mut b, T, &mid), None);
    }

    #[test]
    fn wire_shape_pinned() {
        // 线形逐字节钉板（P1-1 txid 头 + D2 单段同形）。
        let mut b = [0u8; 256];
        assert_eq!(encode_lookup(&mut b, T, b"f"), Some(HDR + 2));
        let mut m = vec![OP_LOOKUP];
        m.extend_from_slice(&T.to_le_bytes());
        m.extend_from_slice(&[1, b'f']);
        assert_eq!(&b[..m.len()], &m[..]);
        assert_eq!(encode_get(&mut b, T, b"f", 7), Some(HDR + 2 + 4));
        m[0] = OP_GET;
        m.extend_from_slice(&7u32.to_le_bytes());
        assert_eq!(&b[..m.len()], &m[..]);
        let n = encode_put(&mut b, T, 9, b"a.bin", 0, b"hi").unwrap();
        let mut m = vec![OP_PUT];
        m.extend_from_slice(&T.to_le_bytes());
        m.extend_from_slice(&9u32.to_le_bytes()); // held 紧跟请求号
        m.extend_from_slice(&[5]);
        m.extend_from_slice(b"a.bin");
        m.extend_from_slice(&0u32.to_le_bytes());
        m.extend_from_slice(&[2]);
        m.extend_from_slice(b"hi");
        assert_eq!(&b[..n], &m[..]);
    }

    #[test]
    fn v1_ops_take_paths() {
        // PUT/TRUNC/GET 名域升路径：多段路径直通（服务端树 C-0 刀 2 消费）。
        round_put(b"d\0f.bin", 0, b"hi");
        let mut b = [0u8; 256];
        let n = encode_trunc(&mut b, T, 0, b"d\0f.bin", 9).unwrap();
        assert_eq!(
            parse_request(&b[..n]),
            Some(Req::Trunc { path: b"d\0f.bin", size: 9, held: 0 })
        );
        let n = encode_get(&mut b, T, b"d\0f.bin", 3).unwrap();
        assert_eq!(parse_request(&b[..n]), Some(Req::Get { path: b"d\0f.bin", off: 3 }));
    }

    #[test]
    fn path_ops_trailing_rejected() {
        let t = T.to_le_bytes();
        assert_eq!(parse_request(&[OP_MKDIR, t[0], t[1], t[2], t[3], 1, b'a', 0]), None); // MKDIR 尾随
        assert_eq!(parse_request(&[OP_LOOKUP, t[0], t[1], t[2], t[3], 1, b'a', 0]), None); // LOOKUP 尾随
        assert_eq!(
            parse_request(&[OP_STAT, t[0], t[1], t[2], t[3], 2, b'a', 0, b'b', 0]),
            None
        ); // STAT 尾随（尾随字节含 NUL 同拒）
        assert_eq!(
            parse_request(&[OP_UNLINK, t[0], t[1], t[2], t[3], 2, b'a', 0, b'b']),
            None
        ); // UNLINK 尾随
        // READDIR：start 之后多一字节 / start 截断（3 字节）/ start 缺席。
        assert_eq!(
            parse_request(&[OP_READDIR, t[0], t[1], t[2], t[3], 1, b'a', 0, 0, 0, 0, 0]),
            None
        );
        assert_eq!(parse_request(&[OP_READDIR, t[0], t[1], t[2], t[3], 1, b'a', 0, 0, 0]), None);
        assert_eq!(parse_request(&[OP_READDIR, t[0], t[1], t[2], t[3], 1, b'a']), None);
        // 恰形通过（start LE 原样回读）。
        assert_eq!(
            parse_request(&[OP_READDIR, t[0], t[1], t[2], t[3], 1, b'a', 1, 2, 3, 4]),
            Some(Req::Readdir { path: b"a", start: 0x0403_0201 })
        );
    }

    #[test]
    fn path_parse_nlen_boundary() {
        // nlen 声 200：名在场也拒（总长帽 parse 侧同门）。
        let mut m = vec![OP_LOOKUP];
        m.extend_from_slice(&T.to_le_bytes());
        m.push(200);
        m.extend_from_slice(&[b'q'; 200]);
        assert_eq!(parse_request(&m), None);
        // nlen 声 3 实给 2（名截断）→ None。
        assert_eq!(
            parse_request(&[OP_LOOKUP, T.to_le_bytes()[0], 0, 0, 0, 3, b'a', b'b']),
            None
        );
    }

    #[test]
    fn path_op_out_capacity() {
        // 路径型编码器容量门：贴合过、差一拒（p = 9B 路径 → 恰 15 / 差一 14）。
        let p = b"aaaa\0bbbb";
        // READDIR 比 LOOKUP 多 4 字节 start：p = 9B 路径 → 恰 19 / 差一 18。
        let mut b = [0u8; HDR + 1 + 9 + 4];
        assert_eq!(encode_readdir(&mut b, T, p, 9), Some(19));
        let mut b = [0u8; HDR + 1 + 9 + 3];
        assert_eq!(encode_readdir(&mut b, T, p, 9), None);
        // 恰形 roundtrip（start 原样回读）。
        let mut b = [0u8; 19];
        let n = encode_readdir(&mut b, T, p, 9).unwrap();
        assert_eq!(parse_request(&b[..n]), Some(Req::Readdir { path: p, start: 9 }));
        // 其余路径型编码器不变：p = 9B 路径 → 恰 15 / 差一 14。
        let mut b = [0u8; 15];
        assert_eq!(encode_lookup(&mut b, T, p), Some(15));
        let mut b = [0u8; 14];
        assert_eq!(encode_lookup(&mut b, T, p), None);
    }

    #[test]
    fn reply_stat_roundtrip() {
        let mut b = [0u8; 16];
        let n = encode_reply_stat(&mut b, T, TYPE_DIR, 4096).unwrap();
        assert_eq!(n, 10);
        assert_eq!(hdr_txid(&b[..n]), Some(T));
        assert_eq!(parse_reply_stat(&b[..n]), Some(Ok((TYPE_DIR, 4096u32))));
        let n = encode_reply_stat(&mut b, T, TYPE_FILE, 0).unwrap();
        assert_eq!(parse_reply_stat(&b[..n]), Some(Ok((TYPE_FILE, 0u32))));
        // 错误应答：恰 5 字节 st+txid；带尾随 → None。
        let n = encode_reply_status(&mut b, T, ST_NOENT).unwrap();
        assert_eq!(parse_reply_stat(&b[..n]), Some(Err(ST_NOENT)));
        assert_eq!(parse_reply_stat(b"\x01\x00"), None);
        // 畸形：st=0 面长度 ≠ 10（截断/超长）。
        assert_eq!(parse_reply_stat(&[0u8; 9]), None);
        assert_eq!(parse_reply_stat(&[0u8; 11]), None);
        // out 不足。
        let mut tiny = [0u8; 9];
        assert_eq!(encode_reply_stat(&mut tiny, T, TYPE_FILE, 0), None);
    }

    // ---- txid 面（P1-1）----

    #[test]
    fn txid_header_roundtrip() {
        // txid 双向回显钉板：全编码器同偏移落号，hdr_txid 直读同值。
        let mut b = [0u8; 256];
        for txid in [1u32, 7, 0x7F_FF_FF_FF, u32::MAX] {
            let n = encode_put(&mut b, txid, 0, b"f", 0, b"x").unwrap();
            assert_eq!(hdr_txid(&b[..n]), Some(txid));
            let n = encode_trunc(&mut b, txid, 0, b"f", 0).unwrap();
            assert_eq!(hdr_txid(&b[..n]), Some(txid));
            let n = encode_reply_wr(&mut b, txid, ST_BUSY, 0).unwrap();
            assert_eq!(hdr_txid(&b[..n]), Some(txid));
            let n = encode_get(&mut b, txid, b"f", 0).unwrap();
            assert_eq!(hdr_txid(&b[..n]), Some(txid));
            let n = encode_list(&mut b, txid).unwrap();
            assert_eq!(hdr_txid(&b[..n]), Some(txid));
            let n = encode_lookup(&mut b, txid, b"f").unwrap();
            assert_eq!(hdr_txid(&b[..n]), Some(txid));
            let n = encode_statfs(&mut b, txid).unwrap();
            assert_eq!(hdr_txid(&b[..n]), Some(txid));
            let n = encode_reply_status(&mut b, txid, ST_FULL).unwrap();
            assert_eq!(hdr_txid(&b[..n]), Some(txid));
            let n = encode_reply_get(&mut b, txid, 0, b"x", false).unwrap();
            assert_eq!(hdr_txid(&b[..n]), Some(txid));
            let n = encode_reply_list(&mut b, txid, b"a b").unwrap();
            assert_eq!(hdr_txid(&b[..n]), Some(txid));
            let n = encode_readdir(&mut b, txid, b"f", 3).unwrap();
            assert_eq!(hdr_txid(&b[..n]), Some(txid));
            let n = encode_reply_dir(&mut b, txid, b"a\0b", &[TYPE_FILE, TYPE_DIR], false).unwrap();
            assert_eq!(hdr_txid(&b[..n]), Some(txid));
            let n = encode_reply_stat(&mut b, txid, TYPE_DIR, 3).unwrap();
            assert_eq!(hdr_txid(&b[..n]), Some(txid));
            let n = encode_reply_statfs(&mut b, txid, &zero_statfs()).unwrap();
            assert_eq!(hdr_txid(&b[..n]), Some(txid));
        }
        // 截断帧（<HDR）取不出 txid；恰 HDR 边界可取。
        assert_eq!(hdr_txid(&[OP_LIST, 1, 2, 3]), None);
        let mut m = vec![OP_LIST];
        m.extend_from_slice(&9u32.to_le_bytes());
        assert_eq!(hdr_txid(&m), Some(9));
        // 纯偏移读：不判 op/st 合法性（0 号也直读——判别面归 parse_*）。
        assert_eq!(hdr_txid(&[0xFF, 0, 0, 0, 0]), Some(0));
        // 头长钉板。
        assert_eq!(HDR, 5);
    }

    // ---- STATFS 面（C-2 刀 2）----

    fn zero_statfs() -> Statfs {
        Statfs { total_sectors: 0, spc: 0, cluster_count: 0, free_clusters: 0, sector_sz: 0 }
    }

    #[test]
    fn statfs_roundtrip() {
        // 请求恰 5 字节（无路径参，LIST 同形）+ 应答五字段逐位回读（造数 =
        // mkfat 默认卷几何真值：2032 扇区/4 spc/506 簇/500 闲/512B 扇区）。
        let mut b = [0u8; 32];
        assert_eq!(encode_statfs(&mut b, T), Some(HDR));
        let mut m = vec![OP_STATFS];
        m.extend_from_slice(&T.to_le_bytes());
        assert_eq!(&b[..HDR], &m[..]);
        assert_eq!(parse_request(&b[..HDR]), Some(Req::Statfs));
        let s = Statfs {
            total_sectors: 2032,
            spc: 4,
            cluster_count: 506,
            free_clusters: 500,
            sector_sz: 512,
        };
        let n = encode_reply_statfs(&mut b, T, &s).unwrap();
        assert_eq!(n, STATFS_REPLY_LEN);
        assert_eq!(hdr_txid(&b[..n]), Some(T));
        assert_eq!(parse_reply_statfs(&b[..n]), Some(Ok(s)));
        // u32 极值不漂（五字段全宽钉板）。
        let s = Statfs {
            total_sectors: u32::MAX,
            spc: u32::MAX,
            cluster_count: u32::MAX,
            free_clusters: u32::MAX,
            sector_sz: u32::MAX,
        };
        let n = encode_reply_statfs(&mut b, T, &s).unwrap();
        assert_eq!(parse_reply_statfs(&b[..n]), Some(Ok(s)));
        // 错误应答：恰 5 字节 st+txid（无卷面语义复用 ST_NOENT）。
        let n = encode_reply_status(&mut b, T, ST_NOENT).unwrap();
        assert_eq!(parse_reply_statfs(&b[..n]), Some(Err(ST_NOENT)));
    }

    #[test]
    fn statfs_malformed() {
        // 请求尾随字节 = 野值拒（LIST 同门）；头截断（<HDR）同拒。
        assert_eq!(parse_request(&[OP_STATFS, 0]), None);
        assert_eq!(parse_request(&[OP_STATFS]), None);
        // st=0 面长度 != 25：空 / 截断 / 超长。
        assert_eq!(parse_reply_statfs(b""), None);
        assert_eq!(parse_reply_statfs(&[0u8; STATFS_REPLY_LEN - 1]), None);
        assert_eq!(parse_reply_statfs(&[0u8; STATFS_REPLY_LEN + 1]), None);
        // 错误应答带尾随字节。
        assert_eq!(parse_reply_statfs(b"\x01\x00"), None);
        // out 不足：空 / 差一。
        assert_eq!(encode_statfs(&mut [], T), None);
        assert_eq!(encode_reply_statfs(&mut [], T, &zero_statfs()), None);
        let mut tiny = [0u8; STATFS_REPLY_LEN - 1];
        assert_eq!(encode_reply_statfs(&mut tiny, T, &zero_statfs()), None);
    }

    // ---- READDIR 分页（2026-11-29 分页刀）：装配面、应答编解码 ----

    fn dir_hdr(dlen: u8, more: u8) -> Vec<u8> {
        let mut m = vec![ST_OK];
        m.extend_from_slice(&T.to_le_bytes());
        m.extend_from_slice(&[dlen, more]);
        m
    }

    /// k 个 1 字节名的 NUL 连接 blob（长 2k − 1；配 k 个类型字节后载荷 3k − 1）。
    fn one_char_names(k: usize) -> Vec<u8> {
        let mut names = Vec::new();
        for i in 0..k {
            if i > 0 {
                names.push(0);
            }
            names.push(b'a');
        }
        names
    }

    /// 线形钉板：`[0][txid][dlen][more][names][ty]`，ty 紧随 names；txid 回显。
    #[test]
    fn reply_dir_wire_shape() {
        let mut b = [0u8; 256];
        let names = b"f.bin\0sub\0t.hex";
        let ty = [TYPE_FILE, TYPE_DIR, TYPE_FILE];
        let n = encode_reply_dir(&mut b, T, names, &ty, true).unwrap();
        let mut m = vec![ST_OK];
        m.extend_from_slice(&T.to_le_bytes());
        m.extend_from_slice(&[names.len() as u8, 1]);
        m.extend_from_slice(names);
        m.extend_from_slice(&ty);
        assert_eq!(&b[..n], &m[..]);
        assert_eq!(n, DIR_HDR + names.len() + ty.len());
        assert_eq!(hdr_txid(&b[..n]), Some(T));
        assert_eq!(parse_reply_dir(&b[..n]), Some(Ok(DirReply { names, ty: &ty, more: true })));
        // 空目录：空页 + more=0 合法（客户端收到即停）。
        let n = encode_reply_dir(&mut b, T, b"", &[], false).unwrap();
        assert_eq!(n, DIR_HDR);
        assert_eq!(parse_reply_dir(&b[..n]), Some(Ok(DirReply { names: b"", ty: b"", more: false })));
        // 错误应答：恰 5 字节 st+txid。
        let n = encode_reply_status(&mut b, T, ST_NOENT).unwrap();
        assert_eq!(parse_reply_dir(&b[..n]), Some(Err(ST_NOENT)));
        // more 位野值（非 0/1）：`!= 0` 判真（GET 同款宽容面）。
        let mut wild = m.clone();
        wild[6] = 2;
        assert!(parse_reply_dir(&wild).unwrap().unwrap().more);
        // 应答之后多出字节 = 类型数组变长 = 与名数不齐，拒（类型数组的长
        // 没有显式字段，靠「消息到此为止」定界——调用方须按实收长度切片）。
        wild.extend_from_slice(&[0xEE; 4]);
        assert_eq!(parse_reply_dir(&wild), None);
    }

    /// 畸形面：截断、类型数组与名数不齐、空页报 more、未知类型、载荷超帽、
    /// 非规范名 blob——一律 None（客户端按断链处理，不在空页上空转）。
    #[test]
    fn reply_dir_malformed() {
        assert_eq!(parse_reply_dir(b""), None);
        assert_eq!(parse_reply_dir(b"\x00\x01"), None); // 头截断
        assert_eq!(parse_reply_dir(b"\x01\x00"), None); // 错误应答带尾随
        assert_eq!(parse_reply_dir(&[ST_OK, 0, 0, 0, 0, 0]), None); // 缺 more 字节
        // names 截断：dlen 声 5 实给 3。
        let mut m = dir_hdr(5, 0);
        m.extend_from_slice(b"a\0b");
        assert_eq!(parse_reply_dir(&m), None);
        // 类型数组与名数不齐（两名给一型 / 两名给三型）。
        let mut m = dir_hdr(3, 0);
        m.extend_from_slice(b"a\0b");
        m.push(TYPE_FILE);
        assert_eq!(parse_reply_dir(&m), None, "少一型");
        let mut m = dir_hdr(3, 0);
        m.extend_from_slice(b"a\0b");
        m.extend_from_slice(&[TYPE_FILE, TYPE_FILE, TYPE_FILE]);
        assert_eq!(parse_reply_dir(&m), None, "多一型");
        // 空页报 more。
        assert_eq!(parse_reply_dir(&dir_hdr(0, 1)), None);
        // 未知类型字节。
        let mut m = dir_hdr(1, 0);
        m.extend_from_slice(&[b'a', 2]);
        assert_eq!(parse_reply_dir(&m), None);
        let mut m = dir_hdr(1, 0);
        m.extend_from_slice(&[b'a', 255]);
        assert_eq!(parse_reply_dir(&m), None);
        // 非规范名 blob（首 NUL / 尾 NUL / 连续 NUL）：类型数按字面项数配齐也拒
        // （拒在规范形检查上，不是靠项数不齐）。
        for blob in [&b"\0a\0\0b"[..], &b"a\0b\0"[..], &b"a\0\0\0b"[..]] {
            let mut m = dir_hdr(blob.len() as u8, 0);
            m.extend_from_slice(blob);
            m.extend_from_slice(&vec![TYPE_FILE; dir_count(blob)]);
            assert_eq!(parse_reply_dir(&m), None, "非规范名 blob {blob:?}");
            assert_eq!(encode_reply_dir(&mut [0u8; 64], T, blob, &vec![TYPE_FILE; dir_count(blob)], false), None);
        }
        // 载荷超 DIR_PAGE_MAX 拒：多出帽上最多一项（DIR_PAGE_MAX_CNT + 1 个
        // 1 字节名）；恰在帽内（DIR_PAGE_MAX_CNT 个）通过。
        let k = DIR_PAGE_MAX_CNT + 1;
        let names = one_char_names(k);
        assert!(names.len() + k > DIR_PAGE_MAX);
        let mut m = dir_hdr(names.len() as u8, 0);
        m.extend_from_slice(&names);
        m.extend_from_slice(&vec![TYPE_FILE; k]);
        assert_eq!(parse_reply_dir(&m), None);
        let names = one_char_names(DIR_PAGE_MAX_CNT);
        assert!(names.len() + DIR_PAGE_MAX_CNT <= DIR_PAGE_MAX);
        let mut m = dir_hdr(names.len() as u8, 0);
        m.extend_from_slice(&names);
        m.extend_from_slice(&vec![TYPE_FILE; DIR_PAGE_MAX_CNT]);
        assert_eq!(parse_reply_dir(&m).unwrap().unwrap().ty.len(), DIR_PAGE_MAX_CNT);
    }

    /// 编码器的拒面（编不出就拒绝——服务端 bug 在编码口炸响，不带着坏页
    /// 上线）与容量门。
    #[test]
    fn encode_reply_dir_rejects() {
        let mut b = [0u8; 256];
        assert_eq!(encode_reply_dir(&mut b, T, b"a\0b", &[TYPE_FILE], false), None, "少一型");
        assert_eq!(
            encode_reply_dir(&mut b, T, b"a\0b", &[TYPE_FILE, TYPE_DIR, TYPE_FILE], false),
            None
        ); // 多一型
        assert_eq!(encode_reply_dir(&mut b, T, b"", &[], true), None, "空页报 more");
        assert_eq!(encode_reply_dir(&mut b, T, b"a", &[7], false), None, "未知类型");
        assert_eq!(encode_reply_dir(&mut b, T, b"", &[TYPE_FILE], false), None, "空名列给类型");
        // 载荷超帽（编码器只看协议帽）：比帽上最多一项多一个的 1 字节名。
        let k = DIR_PAGE_MAX_CNT + 1;
        let names = one_char_names(k);
        assert_eq!(encode_reply_dir(&mut b, T, &names, &vec![TYPE_FILE; k], true), None);
        // more=true 的非尾页合法（至少一项）。
        assert_eq!(encode_reply_dir(&mut b, T, b"a\0b", &[TYPE_FILE, TYPE_DIR], true), Some(12));
        // 容量门：贴合过、差一拒。
        let mut fit = [0u8; 12];
        assert_eq!(encode_reply_dir(&mut fit, T, b"a\0b", &[TYPE_FILE, TYPE_DIR], true), Some(12));
        let mut short = [0u8; 11];
        assert_eq!(encode_reply_dir(&mut short, T, b"a\0b", &[TYPE_FILE, TYPE_DIR], true), None);
    }

    /// 装配面：名 NUL 连接、类型同序追记、载荷帽内能装多少、被拒不改页。
    #[test]
    fn dir_page_push_budget() {
        let mut names = [0u8; DIR_PAGE_MAX];
        let mut ty = [0u8; DIR_PAGE_MAX_CNT];
        let mut page = DirPage::new(&mut names, &mut ty);
        assert_eq!((page.names_len(), page.count()), (0, 0));
        assert!(page.push(b"f.bin", TYPE_FILE));
        assert!(page.push(b"sub", TYPE_DIR));
        assert_eq!(&page.names()[..page.names_len()], b"f.bin\0sub");
        assert_eq!(&page.types()[..page.count()], &[TYPE_FILE, TYPE_DIR]);
        // 8.3 显示名（12 字符）：首项 13 字节载荷、之后每项 14——装到第 17 项
        // （13 + 16×14 = 237 ≤ 240），第 18 项（251）放不下。
        let mut names = [0u8; DIR_PAGE_MAX];
        let mut ty = [0u8; DIR_PAGE_MAX_CNT];
        let mut page = DirPage::new(&mut names, &mut ty);
        let long = b"LONGNAME.EXT";
        let mut pushed = 0usize;
        loop {
            let before = (page.names_len(), page.count());
            if !page.push(long, TYPE_FILE) {
                assert_eq!((page.names_len(), page.count()), before, "被拒不改页");
                break;
            }
            pushed += 1;
        }
        assert_eq!(pushed, 17);
        assert_eq!((page.names_len(), page.count()), (12 + 16 * 13, 17));
        assert_eq!(page.names_len() + page.count(), 237);
        // 帽内还剩 3 字节：1 字节名（分隔 + 名 + 类型）装得下——所以调用方
        // 必须在第一次被拒时就停手（被拒的项是下一页的首项，跳过它就丢了）。
        assert!(page.push(b"x", TYPE_DIR));
        assert!(!page.push(b"y", TYPE_DIR));
        // 空名 / 带 NUL 的名不入页。
        let mut names = [0u8; DIR_PAGE_MAX];
        let mut ty = [0u8; DIR_PAGE_MAX_CNT];
        let mut page = DirPage::new(&mut names, &mut ty);
        assert!(!page.push(b"", TYPE_FILE));
        assert!(!page.push(b"a\0b", TYPE_FILE));
        assert_eq!((page.names_len(), page.count()), (0, 0));
        // 缓冲给小了按小了算：不越界、不放不下。
        let mut names = [0u8; 9];
        let mut ty = [0u8; 1];
        let mut page = DirPage::new(&mut names, &mut ty);
        assert!(page.push(b"abcd", TYPE_FILE));
        assert!(!page.push(b"e", TYPE_FILE), "类型缓冲只备了一项");
        assert_eq!((page.names_len(), page.count()), (4, 1));
        let mut names = [0u8; 6];
        let mut ty = [0u8; DIR_PAGE_MAX_CNT];
        let mut page = DirPage::new(&mut names, &mut ty);
        assert!(page.push(b"abc", TYPE_FILE));
        assert!(page.push(b"de", TYPE_FILE), "名缓冲剩 3 字节：分隔 + 2 字节名恰好");
        assert_eq!((page.names_len(), page.count()), (6, 2));
        assert!(!page.push(b"z", TYPE_DIR));
    }

    /// 最省的项（1 字节名）：一页恰装 DIR_PAGE_MAX_CNT 项，再多一项放不下
    /// ——常量的推导钉板（首项 2 字节、其后每项 3 字节）。
    #[test]
    fn dir_page_min_names() {
        let mut names = [0u8; DIR_PAGE_MAX];
        let mut ty = [0u8; DIR_PAGE_MAX_CNT];
        let mut page = DirPage::new(&mut names, &mut ty);
        let mut pushed = 0usize;
        while page.push(b"a", TYPE_FILE) {
            pushed += 1;
            assert!(page.names_len() + page.count() <= DIR_PAGE_MAX, "载荷越帽");
        }
        assert_eq!(pushed, DIR_PAGE_MAX_CNT);
        assert_eq!(page.names_len() + page.count(), 2 + 3 * (DIR_PAGE_MAX_CNT - 1));
        assert_eq!(DIR_PAGE_MAX_CNT, 80);
        // 整页原样编得出去（装配面与编码器同一顶帽）。
        let mut out = [0u8; 256];
        let n = encode_reply_dir(&mut out, T, page.names(), page.types(), true).unwrap();
        assert_eq!(n, DIR_HDR + page.names_len() + page.count());
        assert_eq!(parse_reply_dir(&out[..n]).unwrap().unwrap().ty.len(), DIR_PAGE_MAX_CNT);
    }

    /// 项数：空 blob 0；首项前与末项后无 NUL；空名也按字面数（规范形由
    /// 装配面保证，解析面另拒非规范形）。
    #[test]
    fn dir_count_shapes() {
        assert_eq!(dir_count(b""), 0);
        assert_eq!(dir_count(b"a"), 1);
        assert_eq!(dir_count(b"a\0b"), 2);
        assert_eq!(dir_count(b"a\0\0b"), 3);
        assert_eq!(dir_count(b"\0a"), 2);
    }

    #[test]
    fn st_codes_unique() {
        // 状态码不撞号（语义按值钉板——AI 可读面：新增码必过此断言再入册）。
        let all = [ST_OK, ST_NOENT, ST_FULL, ST_BAD, ST_NOEMPTY, ST_EXISTS, ST_BUSY, ST_CONFLICT];
        // 忙码按值钉板（fs 私有应答通道刀入册：写事务被别的活进程占着）。
        assert_eq!(ST_BUSY, 6);
        // 续写撞车码按值钉板（闲置落盘刀入册：落盘之后文件被别的写者重写过）。
        assert_eq!(ST_CONFLICT, 7);
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                assert_ne!(all[i], all[j], "状态码撞号：{} vs {}", all[i], all[j]);
            }
        }
        // 刀 2 帽常量在册（双侧同步义务的服务端锚；C-2 刀 2 起含启动
        // 预建保留槽：17 = 16 用户 + 1 etc，9 = 8 用户 + 1 mtab）。
        assert_eq!(DIR_COUNT_MAX, 17);
    }

    /// 编码器对每一档出缓冲容量（0..=300）× 每一档载荷：不 panic；入参合法且放得下就一定编得出、
    /// 放不下一定拒，入参非法则任何容量都拒；编出来的长度恰好是线形需要的字节数、缓冲其余字节
    /// 一字不动、解回来字段相同；拒绝时缓冲一字不动——「编不出就拒绝，不截断」的双向面。
    #[test]
    fn encoders_accept_exactly_what_fits_and_round_trip_it() {
        let payload: Vec<u8> = (0..=255u8).cycle().take(300).collect();
        let statfs = Statfs {
            total_sectors: 16384,
            spc: 4,
            cluster_count: 4094,
            free_clusters: 4000,
            sector_sz: 512,
        };
        let mut deep = Vec::new(); // 恰到深度帽（8 段）
        for i in 0..PATH_DEPTH_MAX {
            if i > 0 {
                deep.push(0);
            }
            deep.extend_from_slice(b"LVL");
        }
        let mut deeper = deep.clone(); // 9 段：超帽
        deeper.push(0);
        deeper.extend_from_slice(b"ONE");
        let long_seg: Vec<u8> = vec![b'X'; NAME_MAX + 1];
        let max_seg: Vec<u8> = vec![b'X'; NAME_MAX];

        macro_rules! sweep {
            ($enc:expr, $need:expr, $check:expr) => {{
                for cap in 0..=300usize {
                    let mut o = vec![0xEEu8; cap];
                    let got = $enc(&mut o);
                    let need: Option<usize> = $need;
                    assert_eq!(
                        got.is_some(),
                        need.is_some_and(|n| cap >= n),
                        "放得下就该编得出、放不下就该拒：cap={cap} need={need:?} got={got:?}"
                    );
                    if let Some(n) = got {
                        assert_eq!(n, need.unwrap(), "报的长度不是线形需要的字节数：cap={cap}");
                        assert!(o[n..].iter().all(|&b| b == 0xEE), "越界写：cap={cap}");
                        $check(&o[..n]);
                    } else {
                        assert!(o.iter().all(|&b| b == 0xEE), "拒绝时缓冲须一字不动：cap={cap}");
                    }
                }
            }};
        }

        // —— 定长与路径型请求
        sweep!(|o: &mut [u8]| encode_list(o, T), Some(HDR), |m| assert_eq!(parse_request(m), Some(Req::List)));
        sweep!(|o: &mut [u8]| encode_statfs(o, T), Some(HDR), |m| assert_eq!(parse_request(m), Some(Req::Statfs)));
        sweep!(
            |o: &mut [u8]| encode_trunc(o, T, 7, b"A.BIN", 99),
            Some(WR_HDR + 1 + 5 + 4),
            |m| assert_eq!(parse_request(m), Some(Req::Trunc { path: b"A.BIN", size: 99, held: 7 }))
        );
        sweep!(
            |o: &mut [u8]| encode_get(o, T, b"DIR\0X.Y", 192),
            Some(HDR + 1 + 7 + 4),
            |m| assert_eq!(parse_request(m), Some(Req::Get { path: b"DIR\0X.Y", off: 192 }))
        );
        sweep!(
            |o: &mut [u8]| encode_readdir(o, T, b"DIR", 3),
            Some(HDR + 1 + 3 + 4),
            |m| assert_eq!(parse_request(m), Some(Req::Readdir { path: b"DIR", start: 3 }))
        );
        sweep!(
            |o: &mut [u8]| encode_readdir(o, T, b"", 0),
            Some(HDR + 1 + 4),
            |m| assert_eq!(parse_request(m), Some(Req::Readdir { path: b"", start: 0 }))
        );
        sweep!(
            |o: &mut [u8]| encode_lookup(o, T, b""),
            Some(HDR + 1),
            |m| assert_eq!(parse_request(m), Some(Req::Lookup { path: b"" }))
        );
        sweep!(
            |o: &mut [u8]| encode_lookup(o, T, &deep),
            Some(HDR + 1 + deep.len()),
            |m| assert_eq!(parse_request(m), Some(Req::Lookup { path: &deep[..] }))
        );
        sweep!(
            |o: &mut [u8]| encode_stat(o, T, &max_seg),
            Some(HDR + 1 + max_seg.len()),
            |m| assert_eq!(parse_request(m), Some(Req::Stat { path: &max_seg[..] }))
        );
        sweep!(
            |o: &mut [u8]| encode_mkdir(o, T, b"WORK"),
            Some(HDR + 1 + 4),
            |m| assert_eq!(parse_request(m), Some(Req::Mkdir { path: b"WORK" }))
        );
        sweep!(
            |o: &mut [u8]| encode_unlink(o, T, b"DIR\0EMPTY"),
            Some(HDR + 1 + 9),
            |m| assert_eq!(parse_request(m), Some(Req::Unlink { path: b"DIR\0EMPTY" }))
        );
        // 坏路径（空 / 超深度 / 段超帽 / 空段）：任何容量都拒。读面三 op 的空路径是根寻址，
        // 另算（上面已钉），所以这里对它们不放空路径。
        for bad in [&deeper[..], &long_seg[..], &b"A\0\0B"[..], &b"A\0"[..], &b"\0A"[..]] {
            sweep!(|o: &mut [u8]| encode_put(o, T, 0, bad, 0, b"x"), None, |_| ());
            sweep!(|o: &mut [u8]| encode_get(o, T, bad, 0), None, |_| ());
            sweep!(|o: &mut [u8]| encode_mkdir(o, T, bad), None, |_| ());
            sweep!(|o: &mut [u8]| encode_unlink(o, T, bad), None, |_| ());
            sweep!(|o: &mut [u8]| encode_lookup(o, T, bad), None, |_| ());
            sweep!(|o: &mut [u8]| encode_stat(o, T, bad), None, |_| ());
            sweep!(|o: &mut [u8]| encode_readdir(o, T, bad, 0), None, |_| ());
            sweep!(|o: &mut [u8]| encode_trunc(o, T, 0, bad, 0), None, |_| ());
        }
        for bad in [&b""[..], &b"A\0\0B"[..]] {
            sweep!(|o: &mut [u8]| encode_put(o, T, 0, bad, 0, b"x"), None, |_| ());
            sweep!(|o: &mut [u8]| encode_get(o, T, bad, 0), None, |_| ());
            sweep!(|o: &mut [u8]| encode_mkdir(o, T, bad), None, |_| ());
            sweep!(|o: &mut [u8]| encode_unlink(o, T, bad), None, |_| ());
            sweep!(|o: &mut [u8]| encode_trunc(o, T, 0, bad, 0), None, |_| ());
        }

        // —— 应答
        sweep!(
            |o: &mut [u8]| encode_reply_status(o, T, ST_NOENT),
            Some(HDR),
            |m| {
                assert_eq!(hdr_txid(m), Some(T));
                assert_eq!(parse_reply_wr(m), Some(Err(ST_NOENT)));
                assert_eq!(parse_reply_get(m), Some(Err(ST_NOENT)));
                assert_eq!(parse_reply_list(m), Some(Err(ST_NOENT)));
                assert_eq!(parse_reply_dir(m), Some(Err(ST_NOENT)));
                assert_eq!(parse_reply_stat(m), Some(Err(ST_NOENT)));
                assert_eq!(parse_reply_statfs(m), Some(Err(ST_NOENT)));
            }
        );
        sweep!(
            |o: &mut [u8]| encode_reply_wr(o, T, ST_OK, 42),
            Some(WR_HDR),
            |m| assert_eq!(parse_reply_wr(m), Some(Ok(42)))
        );
        sweep!(
            |o: &mut [u8]| encode_reply_wr(o, T, ST_BUSY, 0),
            Some(WR_HDR),
            |m| assert_eq!(parse_reply_wr(m), Some(Err(ST_BUSY)))
        );
        sweep!(
            |o: &mut [u8]| encode_reply_stat(o, T, TYPE_DIR, 0),
            Some(10),
            |m| assert_eq!(parse_reply_stat(m), Some(Ok((TYPE_DIR, 0))))
        );
        sweep!(
            |o: &mut [u8]| encode_reply_statfs(o, T, &statfs),
            Some(STATFS_REPLY_LEN),
            |m| assert_eq!(parse_reply_statfs(m), Some(Ok(statfs)))
        );

        // —— 载荷逐档（0..=300 字节）：片 / GET 应答 / LIST 名列
        for dlen in 0..=300usize {
            let data = &payload[..dlen];
            let need = (dlen <= CHUNK).then_some(WR_HDR + 1 + 5 + 5 + dlen);
            sweep!(
                |o: &mut [u8]| encode_put(o, T, 7, b"A.BIN", 5, data),
                need,
                |m| assert_eq!(parse_request(m), Some(Req::Put { path: b"A.BIN", off: 5, data, held: 7 }))
            );
            let need = (dlen <= CHUNK).then_some(11 + dlen);
            sweep!(
                |o: &mut [u8]| encode_reply_get(o, T, 192, data, true),
                need,
                |m| assert_eq!(parse_reply_get(m), Some(Ok(GetReply { off: 192, data, more: true })))
            );
            let need = (dlen <= 255).then_some(6 + dlen);
            sweep!(
                |o: &mut [u8]| encode_reply_list(o, T, data),
                need,
                |m| assert_eq!(parse_reply_list(m), Some(Ok(data)))
            );
        }

        // —— READDIR 应答：0..=100 项
        let mut names = Vec::new();
        for k in 0..=100usize {
            if k > 0 {
                if k > 1 {
                    names.push(0);
                }
                names.extend_from_slice(format!("F{k:03}").as_bytes());
            }
            let ty = vec![if k % 2 == 0 { TYPE_FILE } else { TYPE_DIR }; k];
            let fits = names.len() <= 255 && names.len() + ty.len() <= DIR_PAGE_MAX;
            sweep!(
                |o: &mut [u8]| encode_reply_dir(o, T, &names, &ty, false),
                fits.then_some(DIR_HDR + names.len() + ty.len()),
                |m| assert_eq!(
                    parse_reply_dir(m),
                    Some(Ok(DirReply { names: &names[..], ty: &ty[..], more: false }))
                )
            );
            sweep!(
                |o: &mut [u8]| encode_reply_dir(o, T, &names, &ty, true),
                (fits && k > 0).then_some(DIR_HDR + names.len() + ty.len()),
                |m| assert_eq!(parse_reply_dir(m), Some(Ok(DirReply { names: &names[..], ty: &ty[..], more: true })))
            );
        }
        // 入参非法：类型数组与名数不齐 / 名 blob 非规范形 / 未知类型字节。
        sweep!(|o: &mut [u8]| encode_reply_dir(o, T, b"A\0B", &[TYPE_FILE], false), None, |_| ());
        sweep!(|o: &mut [u8]| encode_reply_dir(o, T, b"\0A", &[TYPE_FILE; 2], false), None, |_| ());
        sweep!(|o: &mut [u8]| encode_reply_dir(o, T, b"A\0", &[TYPE_FILE; 2], false), None, |_| ());
        sweep!(|o: &mut [u8]| encode_reply_dir(o, T, b"A\0\0B", &[TYPE_FILE; 3], false), None, |_| ());
        sweep!(|o: &mut [u8]| encode_reply_dir(o, T, b"A", &[2], false), None, |_| ());
        sweep!(|o: &mut [u8]| encode_reply_dir(o, T, &payload, &[TYPE_FILE], false), None, |_| ());
    }


}

/// 写事务判法（fs 私有应答通道刀：一次只许一个写事务——服务端把关的纯逻辑，零 I/O、宿主可测；
/// fsmgr 的 FAT 暂存槽按它分派）。原先是一个单独的文件 `write_txn.rs`，2026-11-30 并回这里：
/// 开机滚日志的字形子集生成器（`tools/gen-bootlog-cjk.py`）按目录里排在最后的 `.rs` 取字面量，
/// 同目录多一个文件会让它的「重产对拍」自检换一组输入——内联最省事。
pub mod write_txn {
    //! 写事务判法（fs 私有应答通道刀：一次只许一个写事务——服务端把关的
    //! 纯逻辑，零 I/O、宿主可测；fsmgr 的 FAT 暂存槽按它分派）。
    //!
    //! 槽里至多一个未落盘的写事务 `{xid, 名}`，`xid` 由服务端单调发号（非
    //! 零）。每个写请求带 `held`（调用者手里攥着的事务号，0 = 没有）：
    //!
    //! - 槽空、调用者没攥事务 → [`WAct::New`]：开新事务，底稿空白（从 `off`
    //!   起写、前段零填——整件重写的旧语义）。
    //! - 槽空、调用者攥着事务号 → [`WAct::Resume`]（2026-12-01 闲置落盘刀）：
    //!   它的事务被服务端替它落过盘（闲置落盘，见下；主人不明的过了租期被
    //!   回收也是这一种）。新事务的底稿取这个文件在盘上的现内容（「续写时
    //!   读回」），换发新事务号。这个文件在它落盘之后被别的写者重写过 →
    //!   不续，回 [`crate::ST_CONFLICT`]（[`resume_stale`]）——续下去落出来
    //!   的会是两家的半截拼成的一个文件。
    //! - `held` 等于槽的事务号（主人）：同名 → [`WAct::Continue`]；异名 →
    //!   [`WAct::Switch`]（先把旧槽落盘——沿用「一段重定向一个目标」的旧
    //!   语义——再给新名开新事务）。
    //! - `held` 不等于槽的事务号（外人）：主人还活着 → [`WAct::Busy`]（回
    //!   [`crate::ST_BUSY`]，客户端稍等重试）；主人已死 → [`WAct::Reclaim`]
    //!   （残留按旧语义落盘、槽交出来，再开新事务）。
    //!
    //! **闲置落盘**（2026-12-01）：槽里的事务离最近一次写入满
    //! [`IDLE_FLUSH_NS`] 没续写（[`idle_due`]），服务端就替主人把它落盘、把
    //! 槽让出来。活着的写者攥着事务不放（写到一半被挂起的应用、忘了关的
    //! 写句柄）时，别的写者原先要等到帽（90 秒）才失败；现在最多多等这一
    //! 段。落过盘的事务记在 [`FlushLog`] 里（事务号、名、落盘之后这个文件
    //! 的提交序号），主人带着原事务号回来时据此判「盘上还是它落的那一版」。
    //!
    //! 判法不看 `held` 的来历——事务号是服务端发的，诚实的客户端原样带回；
    //! 这不是安全边界（同机进程互信），是并发正确性。
    //!
    //! **主人不明的事务**：写者没随行带自身 Process 句柄时（开机手搭的 svcmgr 是
    //! 这一种——它的句柄表由内核直插，没有自描述对），服务端没法问它的死活。这种
    //! 事务按租期算活：离最近一次写入不到 [`UNKNOWN_OWNER_LEASE_NS`] 算活着（别人
    //! 照旧回忙），过了就算死了（下一个写者回收）——槽不会被永久占住。闲置
    //! 落盘比它先到（半秒对十秒），租期成了闲置落盘的兜底。

    use crate::ST_BUSY;

    /// 服务端对一个写请求（PUT 或 TRUNC）该做的事。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum WAct {
        /// 槽空、调用者没攥事务：开新事务（底稿空白）。
        New,
        /// 槽空、调用者攥着事务号：它的事务被替它落过盘——读回续写，换发
        /// 新事务号；盘上已被别人重写过则回 [`crate::ST_CONFLICT`]。
        Resume,
        /// 主人续写同名（TRUNC = 落盘清槽）。
        Continue,
        /// 主人换目标：旧槽先落盘，再给新名开新事务。
        Switch,
        /// 外人、主人活着：回忙。
        Busy,
        /// 外人、主人已死：残留落盘、槽交出来，再开新事务。
        Reclaim,
    }

    /// 判法。`slot` = `Some((事务号, 槽里的名))` 或 `None`；`owner_alive`
    /// 只在 `slot` 是 `Some` 时有意义。
    pub fn decide(slot: Option<(u32, &[u8])>, owner_alive: bool, held: u32, name: &[u8]) -> WAct {
        match slot {
            None => {
                if held == 0 {
                    WAct::New
                } else {
                    WAct::Resume
                }
            }
            Some((x, sname)) if x != 0 && held == x => {
                if sname == name {
                    WAct::Continue
                } else {
                    WAct::Switch
                }
            }
            Some(_) => {
                if owner_alive {
                    WAct::Busy
                } else {
                    WAct::Reclaim
                }
            }
        }
    }

    /// 这次写之后调用者手里攥着的事务号（写应答的 `now`）：原样回调用者带来的
    /// `held`。它只给「不碰暂存槽的写」用（内存名的 PUT/TRUNC、开槽之前的拒面）
    /// ——这些写不改调用者的事务，回别的值就是替它弄丢：事务被闲置落盘之后槽是
    /// 空的，这时回 0 等于把客户端记的事务号清掉，它回头再写同一个文件就成了
    /// 从零重写，前半截被零盖掉（闲置落盘刀自查实抓）。`slot` 不看：槽里是不是
    /// 别人的事务，与调用者自己攥着什么无关。
    pub fn held_now(slot: Option<(u32, &[u8])>, held: u32) -> u32 {
        let _ = slot;
        held
    }

    /// 忙的状态码就是 [`ST_BUSY`]（编译期钉：判法的 Busy 与协议码同源）。
    pub const BUSY_CODE: u8 = ST_BUSY;

    /// 主人不明的写事务的租期（纳秒）：这么久没有续写就当主人死了。取 10 秒
    /// ——主人不明的写者只有 svcmgr 的账本落账，一气写完（毫秒到一秒级）；真死了
    /// 之后别的写者最多多等这一段。
    pub const UNKNOWN_OWNER_LEASE_NS: u64 = 10 * 1_000_000_000;

    /// 主人不明的事务还在租期内吗。`last_ns` = 它最近一次写入的时刻，`now_ns` =
    /// 现在（都是同一单调时钟的读数）。时钟读不出来（`now_ns` 为 0）按在租期内
    /// 算——宁可多等，不抢可能还活着的写者的槽。
    pub fn lease_alive(last_ns: u64, now_ns: u64) -> bool {
        now_ns.saturating_sub(last_ns) < UNKNOWN_OWNER_LEASE_NS
    }

    /// 写事务闲置多久就落盘让位（纳秒）。取 500 毫秒：事务里的相邻两次 PUT
    /// 只隔一次请求往返（毫秒级；软件模拟下重载时也就几十毫秒），慢写者探针
    /// 的 300 毫秒片间隔仍算一个事务；真停下来的写者，别人最多多等这半秒，
    /// 而不是等到帽的 90 秒。
    pub const IDLE_FLUSH_NS: u64 = 500 * 1_000_000;

    /// 事务闲置到点了吗。`last_ns` = 它最近一次写入的时刻，`now_ns` = 现在
    /// （同一单调时钟）。时钟读不出来（`now_ns` 为 0）按没到点算——落盘要挑
    /// 时机，没有钟就不动。
    pub fn idle_due(last_ns: u64, now_ns: u64) -> bool {
        now_ns != 0 && now_ns.saturating_sub(last_ns) >= IDLE_FLUSH_NS
    }

    /// 事务闲置到点的时刻（服务循环拿它当等待期限的上界：到点要醒来落盘）。
    pub fn idle_deadline(last_ns: u64) -> u64 {
        last_ns.saturating_add(IDLE_FLUSH_NS)
    }

    /// 闲置落盘记录的条数帽：环形表，满了盖掉最旧的。每个进程至多攥着一个
    /// 事务，同时停着的写者不会比进程还多。
    pub const FLUSH_LOG_CAP: usize = 16;

    /// 写事务目标键的最大字节数：路径深度帽 × 每段 11 字节。
    pub const TXN_KEY_MAX: usize = crate::PATH_DEPTH_MAX * 11;

    /// 写事务的目标键：盘上一个文件的路径——各段是定长 11 字节的 8.3 名，首尾
    /// 相接、不加分隔符（定长段不需要）。根目录文件 11 字节，`DATA\0A.LOG` 22 字节。
    /// 判「同名」、闲置落盘记录、提交序号都按整条路径：两个目录里的同名文件是
    /// 两个目标（2026-12-03 FAT 子目录写入刀之前只有一段 8.3 名）。各段怎么从
    /// wire 路径折算归 berry-fatfs（`fat_path_key`），本 crate 只认字节。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct TxnKey {
        bytes: [u8; TXN_KEY_MAX],
        len: u8,
    }

    impl TxnKey {
        /// 根目录文件（一段 8.3 名）。
        pub const fn single(n11: [u8; 11]) -> Self {
            let mut bytes = [0u8; TXN_KEY_MAX];
            let mut i = 0;
            while i < 11 {
                bytes[i] = n11[i];
                i += 1;
            }
            TxnKey { bytes, len: 11 }
        }

        /// 由各段首尾相接的字节构造；空串、长度不是 11 的整倍数（凑不成整段）或
        /// 超过 [`TXN_KEY_MAX`] → `None`。段是定长的：半截的键没有「末段」可言，
        /// 在构造口拒掉，[`Self::last`] / [`Self::depth`] / [`Self::parent`] 对构造
        /// 得出来的每个键都成立（不必再各自设防）。
        pub fn from_bytes(b: &[u8]) -> Option<Self> {
            if b.is_empty() || b.len() % 11 != 0 || b.len() > TXN_KEY_MAX {
                return None;
            }
            let mut bytes = [0u8; TXN_KEY_MAX];
            bytes[..b.len()].copy_from_slice(b);
            Some(TxnKey { bytes, len: b.len() as u8 })
        }

        /// 比较与记录用的字节视图。
        pub fn as_bytes(&self) -> &[u8] {
            &self.bytes[..self.len as usize]
        }

        /// 段数（每段 11 字节）。
        pub const fn depth(&self) -> usize {
            self.len as usize / 11
        }

        /// 末段（文件自己的那一段名）。
        pub fn last(&self) -> [u8; 11] {
            let mut n11 = [0u8; 11];
            let end = self.len as usize;
            n11.copy_from_slice(&self.bytes[end - 11..end]);
            n11
        }

        /// 所在目录的键（根目录文件没有父键）。未用到的尾字节清零——键的相等
        /// 只看在用的那一段，三个构造口都保持这个规范形。
        pub fn parent(&self) -> Option<TxnKey> {
            if self.len <= 11 {
                return None;
            }
            let plen = (self.len - 11) as usize;
            let mut bytes = [0u8; TXN_KEY_MAX];
            bytes[..plen].copy_from_slice(&self.bytes[..plen]);
            Some(TxnKey { bytes, len: plen as u8 })
        }
    }

    /// 服务端替主人落过盘的一个事务：`{事务号, 目标键, 落盘之后这个文件的
    /// 提交序号}`。提交序号由 fsmgr 每落盘一次加一、按文件记——主人回来续
    /// 写时对得上，就说明盘上还是它落的那一版。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct FlushRec {
        /// 事务号（非零）。
        pub xid: u32,
        /// 目标键（文件的整条 8.3 路径）。
        pub key: TxnKey,
        /// 落盘之后这个文件的提交序号。
        pub seq: u32,
    }

    /// 闲置落盘记录表（定长环：满了盖掉最旧的；零分配）。
    #[derive(Clone, Copy, Debug)]
    pub struct FlushLog {
        recs: [Option<FlushRec>; FLUSH_LOG_CAP],
        next: usize,
    }

    impl FlushLog {
        pub const fn new() -> Self {
            FlushLog {
                recs: [None; FLUSH_LOG_CAP],
                next: 0,
            }
        }

        /// 记一笔（同一个事务号不会记两次——事务号单调发号）。
        pub fn record(&mut self, xid: u32, key: TxnKey, seq: u32) {
            self.recs[self.next] = Some(FlushRec { xid, key, seq });
            self.next = (self.next + 1) % FLUSH_LOG_CAP;
        }

        /// 按事务号找记录。
        pub fn find(&self, xid: u32) -> Option<FlushRec> {
            self.recs.iter().flatten().copied().find(|r| r.xid == xid)
        }

        /// 在册的条数。
        pub fn len(&self) -> usize {
            self.recs.iter().flatten().count()
        }

        /// 这个目标键在不在册（任一在册记录的目标是它；被盖掉的不算）。fsmgr 的
        /// 提交序号表淘汰时据此绕开在册的键——键被淘汰后序号查不到，那个事务的
        /// 主人回来续写会被误判成撞车。
        pub fn has_key(&self, key: &TxnKey) -> bool {
            self.recs.iter().flatten().any(|r| r.key == *key)
        }
    }

    /// 续写撞车了吗：`flush_seq` = 这个事务闲置落盘时文件的提交序号（没有
    /// 记录 = `None`——无从判，不拦），`file_seq` = 文件现在的提交序号。两边
    /// 不同 = 落盘之后有人重写过这个文件。
    pub fn resume_stale(flush_seq: Option<u32>, file_seq: u32) -> bool {
        matches!(flush_seq, Some(s) if s != file_seq)
    }

    /// 按文件记提交序号的小表满了，该淘汰哪一条：最旧的**目标不在闲置落盘记录表里
    /// 在册**的那条的下标。在册的事务回来续写时要靠表里的序号判「盘上还是它落的
    /// 那一版」，键被淘汰 = 查不到（按 0 算）= 明明没人动过也被判撞车
    /// （[`resume_stale`]）。小表比记录表长（[`FLUSH_LOG_CAP`] 条记录至多这么多个
    /// 目标）时返回值一定不指着在册的键；全在册（不该发生）退 0。
    pub fn seq_victim<V>(table: &[(TxnKey, V)], flushed: &FlushLog) -> usize {
        table.iter().position(|(k, _)| !flushed.has_key(k)).unwrap_or(0)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn empty_slot_is_new_only_for_a_caller_holding_nothing() {
            assert_eq!(decide(None, true, 0, b"A"), WAct::New);
            assert_eq!(decide(None, false, 0, b"A"), WAct::New);
        }

        #[test]
        fn empty_slot_with_a_held_transaction_resumes() {
            // 2026-12-01 闲置落盘刀：攥着事务号的调用者撞上空槽 = 它的事务被替它落过盘。
            assert_eq!(decide(None, false, 7, b"A"), WAct::Resume);
            assert_eq!(decide(None, true, 7, b"B"), WAct::Resume);
        }

        #[test]
        fn owner_same_name_continues_and_other_name_switches() {
            assert_eq!(decide(Some((7, b"A")), true, 7, b"A"), WAct::Continue);
            assert_eq!(decide(Some((7, b"A")), false, 7, b"A"), WAct::Continue);
            assert_eq!(decide(Some((7, b"A")), true, 7, b"B"), WAct::Switch);
        }

        #[test]
        fn stranger_busy_while_owner_alive_and_reclaims_when_dead() {
            assert_eq!(decide(Some((7, b"A")), true, 0, b"B"), WAct::Busy);
            assert_eq!(decide(Some((7, b"A")), true, 8, b"B"), WAct::Busy);
            assert_eq!(decide(Some((7, b"A")), true, 0, b"A"), WAct::Busy); // 同名的外人也是外人
            assert_eq!(decide(Some((7, b"A")), false, 0, b"B"), WAct::Reclaim);
            assert_eq!(decide(Some((7, b"A")), false, 8, b"A"), WAct::Reclaim);
        }

        #[test]
        fn zero_xid_slot_is_never_owned() {
            // 服务端不发 0 号事务；万一线上出现 0 号槽，谁都不算主人。
            assert_eq!(decide(Some((0, b"A")), true, 0, b"A"), WAct::Busy);
            assert_eq!(decide(Some((0, b"A")), false, 0, b"A"), WAct::Reclaim);
        }

        #[test]
        fn held_now_hands_back_what_the_caller_brought() {
            // 不碰暂存槽的写不改调用者的事务——它攥着什么还回什么（槽空、槽是别人的、
            // 槽是自己的都一样）。原先槽不是自己的时候就回 0：事务被闲置落盘之后
            // 槽是空的，一次内存名的写就把客户端记的事务号弄丢了。
            assert_eq!(held_now(None, 7), 7);
            assert_eq!(held_now(None, 0), 0);
            assert_eq!(held_now(Some((7, b"A")), 7), 7);
            assert_eq!(held_now(Some((7, b"A")), 0), 0);
            assert_eq!(held_now(Some((7, b"A")), 8), 8);
            assert_eq!(held_now(Some((0, b"A")), 9), 9);
        }

        #[test]
        fn busy_code_is_st_busy() {
            assert_eq!(BUSY_CODE, crate::ST_BUSY);
        }

        #[test]
        fn unknown_owner_lease_expires_ten_seconds_after_last_write() {
            let last = 5_000_000_000u64;
            assert!(lease_alive(last, last)); // 刚写过
            assert!(lease_alive(last, last + UNKNOWN_OWNER_LEASE_NS - 1)); // 差一纳秒到期：还在
            assert!(!lease_alive(last, last + UNKNOWN_OWNER_LEASE_NS)); // 到期
            assert!(!lease_alive(last, last + 60_000_000_000)); // 一分钟后
            assert!(lease_alive(last, 0)); // 时钟读不出来（now 为 0）：按活着算
            assert_eq!(UNKNOWN_OWNER_LEASE_NS, 10_000_000_000);
        }

        #[test]
        fn idle_flush_is_due_half_a_second_after_last_write() {
            let last = 5_000_000_000u64;
            assert_eq!(IDLE_FLUSH_NS, 500_000_000);
            assert!(!idle_due(last, last)); // 刚写过
            assert!(!idle_due(last, last + IDLE_FLUSH_NS - 1)); // 差一纳秒：还不到点
            assert!(idle_due(last, last + IDLE_FLUSH_NS)); // 到点
            assert!(idle_due(last, last + 3_000_000_000)); // 三秒之后
            assert!(!idle_due(last, 0)); // 时钟读不出来（now 为 0）：不动
            assert_eq!(idle_deadline(last), last + IDLE_FLUSH_NS);
            assert_eq!(idle_deadline(u64::MAX), u64::MAX); // 饱和，不回绕成「早就到点」
            // 闲置落盘比主人不明的租期先到：租期成了兜底。
            assert!(IDLE_FLUSH_NS < UNKNOWN_OWNER_LEASE_NS);
        }

        /// 8.3 名的 11 字节形（主名后补空格）。
        const A11: [u8; 11] = *b"A          ";
        const B11: [u8; 11] = *b"B          ";

        #[test]
        fn flush_log_finds_by_xid_and_overwrites_the_oldest_when_full() {
            let mut log = FlushLog::new();
            assert_eq!(log.len(), 0);
            assert_eq!(log.find(1), None);
            for i in 0..FLUSH_LOG_CAP as u32 {
                log.record(i + 1, TxnKey::single(A11), 100 + i);
            }
            assert_eq!(log.len(), FLUSH_LOG_CAP);
            for i in 0..FLUSH_LOG_CAP as u32 {
                let r = log.find(i + 1).expect("在册");
                assert_eq!((r.xid, r.key, r.seq), (i + 1, TxnKey::single(A11), 100 + i));
            }
            // 满了再记：盖掉最旧的（事务号 1），其余都在。
            log.record(99, TxnKey::single(B11), 7);
            assert_eq!(log.len(), FLUSH_LOG_CAP);
            assert_eq!(log.find(1), None);
            assert_eq!(log.find(99), Some(FlushRec { xid: 99, key: TxnKey::single(B11), seq: 7 }));
            assert_eq!(log.find(2).map(|r| r.seq), Some(101));
        }

        #[test]
        fn flush_log_has_key_counts_only_records_still_on_the_books() {
            // FAT 子目录写入刀（2026-12-03）：提交序号表淘汰时绕开在册的键。
            let mut two = [0u8; 22];
            two[..11].copy_from_slice(b"DATA       ");
            two[11..].copy_from_slice(&A11);
            let a_in_data = TxnKey::from_bytes(&two).unwrap();
            let mut log = FlushLog::new();
            assert!(!log.has_key(&a_in_data));
            log.record(1, a_in_data, 5);
            assert!(log.has_key(&a_in_data));
            assert!(!log.has_key(&TxnKey::single(A11)), "根目录的同名文件是另一个目标");
            assert!(!log.has_key(&TxnKey::single(B11)));
            // 记满一圈：事务 1 的记录被盖掉，它的键不再在册。
            for i in 0..FLUSH_LOG_CAP as u32 {
                log.record(100 + i, TxnKey::single(B11), i);
            }
            assert!(!log.has_key(&a_in_data), "被盖掉的记录不算在册");
            assert!(log.has_key(&TxnKey::single(B11)));
        }

        #[test]
        fn txn_key_is_the_whole_path() {
            // FAT 子目录写入刀（2026-12-03）：键 = 各段 8.3 名首尾相接；两个目录里的同名
            // 文件是两个目标，判法与记录都按整条路径。
            let a_root = TxnKey::single(A11);
            let mut two = [0u8; 22];
            two[..11].copy_from_slice(b"DATA       ");
            two[11..].copy_from_slice(&A11);
            let a_in_data = TxnKey::from_bytes(&two).unwrap();
            let mut other = [0u8; 22];
            other[..11].copy_from_slice(b"WORK       ");
            other[11..].copy_from_slice(&A11);
            let a_in_work = TxnKey::from_bytes(&other).unwrap();
            assert_eq!(a_root.as_bytes(), &A11);
            assert_eq!(a_in_data.as_bytes(), &two[..]);
            assert_ne!(a_root, a_in_data, "根目录的 A 与 DATA 里的 A 不是同一个目标");
            assert_ne!(a_in_data, a_in_work, "两个目录里的同名文件不是同一个目标");
            // 判法按字节比：槽里是 DATA\0A，主人攥着事务号写 WORK\0A = 换目标。
            assert_eq!(decide(Some((7, a_in_data.as_bytes())), true, 7, a_in_data.as_bytes()), WAct::Continue);
            assert_eq!(decide(Some((7, a_in_data.as_bytes())), true, 7, a_in_work.as_bytes()), WAct::Switch);
            assert_eq!(decide(Some((7, a_in_data.as_bytes())), true, 7, a_root.as_bytes()), WAct::Switch);
            // 域：空串与超长拒；恰帽（8 段 × 11）收。
            assert!(TxnKey::from_bytes(&[]).is_none());
            assert!(TxnKey::from_bytes(&[0u8; TXN_KEY_MAX + 1]).is_none());
            assert_eq!(TxnKey::from_bytes(&[7u8; TXN_KEY_MAX]).unwrap().as_bytes().len(), TXN_KEY_MAX);
            assert_eq!(TXN_KEY_MAX, crate::PATH_DEPTH_MAX * 11);
            // 段数、末段、父键。
            assert_eq!((a_root.depth(), a_in_data.depth()), (1, 2));
            assert_eq!(a_in_data.last(), A11);
            assert_eq!(a_in_data.parent(), Some(TxnKey::single(*b"DATA       ")));
            assert_eq!(a_root.parent(), None);
        }

        #[test]
        fn txn_key_rejects_every_length_that_is_not_whole_segments() {
            // 段是定长 11 字节：长度域逐个过——只有 11 的正整倍数构造得出来。
            // （原先只拒空串与超长：`from_bytes(&[b'A'; 5]).unwrap().last()` 会切片下溢 panic，
            // 12 字节的键 depth() 报 1、parent() 再取 last() 同样 panic。）
            let mut accepted = 0;
            for len in 0..=TXN_KEY_MAX + 1 {
                let b = [0x5Au8; TXN_KEY_MAX + 1];
                let k = TxnKey::from_bytes(&b[..len]);
                if len == 0 || len % 11 != 0 || len > TXN_KEY_MAX {
                    assert!(k.is_none(), "长度 {len} 凑不成整段，须拒");
                    continue;
                }
                let k = k.unwrap();
                accepted += 1;
                assert_eq!(k.as_bytes(), &b[..len], "长度 {len}：在用的那一段逐字节回得出来");
                assert_eq!(k.depth(), len / 11, "长度 {len}");
                assert_eq!(k.last(), [0x5Au8; 11]);
                // 父键链：每上一层少一段，到根目录文件为止。
                let mut cur = Some(k);
                for want in (1..len / 11).rev() {
                    let p = cur.unwrap().parent().unwrap_or_else(|| panic!("长度 {len}：深度 {want} 的键该有父键"));
                    assert_eq!(p.depth(), want);
                    cur = Some(p);
                }
                assert!(cur.unwrap().parent().is_none(), "长度 {len}：根目录文件没有父键");
            }
            assert_eq!(accepted, crate::PATH_DEPTH_MAX, "域 = 1..=8 段");
        }

        #[test]
        fn resume_is_stale_only_when_the_file_was_rewritten_after_the_flush() {
            assert!(!resume_stale(None, 5)); // 没有记录：无从判，不拦
            assert!(!resume_stale(Some(5), 5)); // 盘上还是它落的那一版
            assert!(resume_stale(Some(5), 6)); // 落盘之后有人重写过
            assert!(resume_stale(Some(5), 0)); // 记录在、盘上却没有提交序号——按重写过算（宁可拒）
        }

        #[test]
        fn seq_victim_never_picks_a_key_still_on_the_flush_log() {
            // FAT 子目录写入刀：32 条的小表，前 16 条的目标在闲置落盘记录表里在册。
            let mut table = Vec::new();
            for i in 0..32u32 {
                let mut name = *b"F000       ";
                name[1] = b'0' + (i / 100) as u8;
                name[2] = b'0' + (i / 10 % 10) as u8;
                name[3] = b'0' + (i % 10) as u8;
                let mut two = [0u8; 22];
                two[..11].copy_from_slice(b"WORK       ");
                two[11..].copy_from_slice(&name);
                table.push((TxnKey::from_bytes(&two).unwrap(), i + 1));
            }
            let mut log = FlushLog::new();
            for (i, (k, s)) in table.iter().enumerate().take(16) {
                log.record(100 + i as u32, *k, *s);
            }
            // 连淘汰十条：淘汰的永远是最旧的不在册的那条（删一条后后面的往前挪，下标恒 16），
            // 在册的 16 个键都还在、都排在前面。
            for _ in 0..10 {
                let v = seq_victim(&table, &log);
                assert_eq!(v, 16);
                assert!(!log.has_key(&table[v].0));
                table.remove(v);
            }
            assert_eq!(table.len(), 22);
            assert_eq!(table.iter().filter(|(k, _)| log.has_key(k)).count(), 16);
            // 记录被别的键盖满一圈之后，那 16 个键不再在册——淘汰回到最旧的一条。
            for i in 0..FLUSH_LOG_CAP as u32 {
                log.record(200 + i, TxnKey::single(B11), i);
            }
            assert_eq!(seq_victim(&table, &log), 0);
            // 空表退 0（调用方不会拿它去删，这里只钉返回值不越界）。
            assert_eq!(seq_victim(&table[..0], &log), 0);
        }

        #[test]
        fn sandbox_rejects_traversal_slash_and_control_bytes() {
            for bad in [
                b".".as_slice(),
                b"..",
                b"etc\0..\0passwd",
                b"etc\0.\0mtab",
                b"etc/mtab",
                b"bad\x01name",
                b"del\x7fname",
            ] {
                assert!(!crate::path_valid(bad), "必须拦截越界路径 {:?}", bad);
            }
            for ok in [b"CONF.CFG".as_slice(), b"etc\0mtab", b".env", b"a..b"] {
                assert!(crate::path_valid(ok), "合法路径被误拒 {:?}", ok);
            }
        }

        #[test]
        fn fork_sandbox_roundtrip_and_reject() {
            let mut b = [0u8; 64];
            let n = crate::encode_fork_sandbox(&mut b, 7, b"NOTES").unwrap();
            assert_eq!(
                crate::parse_request(&b[..n]),
                Some(crate::Req::ForkSandbox { app_id: b"NOTES" })
            );
            assert_eq!(crate::encode_fork_sandbox(&mut b, 7, b""), None);
            assert_eq!(crate::encode_fork_sandbox(&mut b, 7, b"../etc"), None);
            assert_eq!(crate::encode_fork_sandbox(&mut b, 7, b".hidden"), None);
            assert_eq!(crate::encode_fork_sandbox(&mut b, 7, &[b'A'; 25]), None);
            for id in [b"A".as_slice(), b"APP", b"APP.X", b"org.demo", &[b'A'; 24]] {
                let n = crate::encode_fork_sandbox(&mut b, 7, id).unwrap();
                assert_eq!(crate::parse_request(&b[..n]), Some(crate::Req::ForkSandbox { app_id: id }));
                b[n - 1] = b'.';
                assert_eq!(crate::parse_request(&b[..n]), None);
            }
            assert_eq!(crate::encode_fork_sandbox(&mut b, 7, b"APP."), None);
        }

        #[test]
        fn release_sandbox_roundtrip_and_reject() {
            let mut b = [0u8; 64];
            let n = crate::encode_release_sandbox(&mut b, 9, 7).unwrap();
            assert_eq!(n, crate::HDR + 4);
            assert_eq!(crate::hdr_txid(&b[..n]), Some(9));
            assert_eq!(
                crate::parse_request(&b[..n]),
                Some(crate::Req::ReleaseSandbox { fork_txid: 7 })
            );
            assert_eq!(crate::encode_release_sandbox(&mut b, 0, 7), None);
            assert_eq!(crate::encode_release_sandbox(&mut b, 9, 0), None);
            assert_eq!(crate::parse_request(&b[..crate::HDR + 3]), None);
            let mut stale = b[..n].to_vec();
            stale[crate::HDR..crate::HDR + 4].copy_from_slice(&0u32.to_le_bytes());
            assert_eq!(crate::parse_request(&stale), None);
        }
    }
}
