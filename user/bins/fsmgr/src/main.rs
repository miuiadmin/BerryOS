//! fsmgr —— P6 A-1 RAM-fs 服务 + A-5/A-6 FAT 读写层（`docs/文件系统设计-v1.0.md`
//! §6 P6 注记：tmpfs before disk——A-5 起读、A-6 起写）。
//!
//! stdhello/bsh 同链（musl target + berry-libc shim）。通道拓扑（svcmgr
//! P6 段搭）：本服务持 env 块 extras[0]（libc `gift2_h()`——fs 服务端端
//! fs_b）+ extras[1]（独占控制）+ 可选 extras[2]（libc `blk_h()`——A-5 起 blk 服务端端 blk_a，vblk 经
//! svcmgr 预拉+自验门后交付）；bsh 持对端 fs_a 的 SEND|RECV dup（gift[3]，
//! libc `fs_h()`）发请求。协议 = berry-fsproto（PUT/TRUNC/GET/LIST + v2
//! 五 op LOOKUP/MKDIR/UNLINK/READDIR/STAT + C-2 刀 2 STATFS 卷级几何/空闲
//! ——无路径参；READDIR 自 2026-11-29 分页刀起一页一答（请求带 start、
//! 应答带类型与 more——目录再大也不丢项），**严格串行 RPC**——一请求一
//! 应答，队列深 1 用量，无乱序
//! 死锁面；P1-1 起每应答回显请求 txid（公共头 5 字节——多 client 共享
//! fs_a 队列时 client 按 txid 甄别弃收他者/迟到应答，见 berry-fsproto
//! 模块头）；存储 = berry-fstree 目录树
//! （RAM-fs——C-0 刀 2 起多段 NUL 路径，单段名 v1 语义零漂移；
//! FILE_COUNT_MAX=9 × RAM_FILE_SIZE_MAX=16KiB + DIR_COUNT_MAX=17 静态堆
//! 预算内——C-2 刀 2 起含启动预建保留槽（/etc + mtab 各占 1，用户可
//! 用面保持 8/16 不因系统自占用收窄））+ **FAT12 读写层**（`fat.rs`——A-6 起 8.3 大写名 staging +
//! TRUNC 即 commit 真写扇区，小写名/多段名走 RAM 树；分层路由与 commit
//! 序见该模块头；v2 五 op 分层（C-0 刀 3 起）：LOOKUP/STAT 未命中回落
//! FAT——单段 8.3 根面 + 多段子目录链（读面），READDIR 未命中回落 FAT
//! 目录，GET 多段同走子目录链；MKDIR/UNLINK 纯 RAM 面——FAT 建删目录
//! 不在 C-0 盒、FAT 文件删除留 v2、`>` 只落根）。启动段 RAM 树预建
//! `/etc/mtab`（C-2 刀 2：uu_df 挂载表回落件——定值一行，见 main 内
//! MTAB_LINE 注）。
//!
//! 服务循环 = echo 同形但 **wait 超时重臂**（关键差异）：echo 的 client
//! （svcmgr）每节流拍必 ping——10s 帽到点 = 断链，trap；本服务的 client
//! （bsh）是交互节奏，长空闲合法——超时重臂续睡（10s 帽续命循环，睡等
//! 不烧 CPU；真断链面 = recv 非 -EAGAIN 错码，照 trap）。
//!
//! **静默无输出**（服务不吵）：诊断走应答 st 码（ST_NOENT/ST_FULL/
//! ST_BAD/ST_EXISTS/ST_NOEMPTY）；例外 = FAT 层 init 失败/会话毒化各打一
//! 行（链断级事件，
//! `FAT ok` 缺失是 smoke 面，原因先行）。链断 → trap 只死自己（`FS ok`
//! 缺失 = smoke FAIL 兜底）。stdin 是 svcmgr 占位 dummy（空 feeder + EOF
//! ——gift[2] 位前的占位项，见 berry-exec gift 注），留队无害、永不读。
//!
//! **应答私有**（fs 私有应答通道刀，2026-11-30）：请求仍到 fs_b 这一条
//! 共用请求端（只有本服务一个人读），应答不再答回共用队列——每个请求
//! 随行带一条自己新建的应答通道的一端，本服务往它答、答完即关。共用队列
//! 时代任何持端者都读得走别人的应答（「应答互劫」：受害方按帽干等 10 秒
//! 或 90 秒），靠「同一时刻只有一个读者」的编排纪律挡着；现在读者各读
//! 各的通道，纪律退成防御。**不带应答通道的请求丢弃、不应答**（旧式客
//! 户端没有可以应答的地方；树里的客户端都经 berry-fsclient，同批改完）。
//! 写请求（PUT/TRUNC）随行再多带一份写者自身的 Process 句柄，暂存槽据
//! 此认写事务的主人死活（见 `fat.rs` 的 `Staged`）——一次只许一个写事
//! 务，别人的写回 ST_BUSY。
//!
//! **写事务闲置自动落盘**（2026-12-01）：事务 500 毫秒没续写，本服务就替主人把它落
//! 盘、把槽让出来（`fat.rs` 的 `idle_flush`——服务循环每转一圈看一眼，空转等待的帽
//! 收到闲置到点为止）；主人带着原事务号回来，读回续写、换发新事务号；落盘之后文件
//! 已被别的写者重写的回 ST_CONFLICT。

mod dispatch;
mod fat;
mod lease;

use berry_libc::io::{blk_h, gift2_h, gift3_h};
use berry_sys::{
    berry_channel_recv, berry_channel_send, berry_clock_read, berry_handle_close,
    berry_object_wait_many, berry_object_wait_one, classify_send, Handle, BERRY_ERR_AGAIN,
    CLOCK_MONOTONIC, SIGNAL_READABLE, SIGNAL_WRITABLE, SendOutcome,
};
use berry_fsproto::{
    encode_reply_dir, encode_reply_get, encode_reply_stat, encode_reply_status,
    encode_reply_wr, hdr_txid, parse_request, DirPage, Req, DIR_PAGE_MAX, DIR_PAGE_MAX_CNT,
    PATH_DEPTH_MAX, PATH_MAX, ST_BAD, ST_EXISTS, ST_FULL, ST_NOENT, ST_OK, TYPE_DIR,
};
use berry_fstree::{ReadDirRes, ReadRes, StatRes, Tree};

use dispatch::{cross_domain_write, public_reserved, readdir_reply, Root};
use fat::{Fat, FatStat, FatStatfs, GetRes};
use lease::{insert as insert_sandbox, take as take_sandbox, SandboxLease};

// 链接种子（stdhello/bsh 同款）：rlib/LTO 按需保留——无引用则 berry-libc
// 的 crt0（含 `_start`）不进链接；`#[used]` 防死码消除。
#[used]
static CRT0_SEED: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

/// 空闲重臂帽：wait READABLE 超时 = 重臂续睡（交互 client 长空闲合法），
/// 非死亡面（echo 的 trap-on-timeout 反例见模块头）。
const TIMEOUT_NS: u64 = 10 * 1_000_000_000;

/// `$appdata` 隔离沙箱通道上限。
const SANDBOX_MAX: usize = 12;

// On AArch64 this remains 40 bytes per slot (h + fork_txid + 24-byte id +
// usize), so recording the generation adds no padding; 12 slots = 480 bytes.
type SandboxClient = SandboxLease;

/// 沙箱路径的两棵树：首段 `tmp` → 共享易失根 `TMP\0<rel>`（无人拥有、重启
/// 即空、仅 RAM）；其余 → 每应用私有 `DATA\0<APP_ID>[\0<rel>]`（RAM 覆盖层
/// + FAT 持久回落，见 serve_sandbox_msg）。超长度或段深上限返 None。
fn rewrite_sandbox_path<'a>(
    app_id: &[u8],
    rel: &[u8],
    out: &'a mut [u8; PATH_MAX],
) -> Option<&'a [u8]> {
    let first = rel.iter().position(|&b| b == 0).unwrap_or(rel.len());
    if rel.len() >= 3 && &rel[..first.min(3)] == b"tmp" && first == 3 {
        // `tmp` / `tmp\0...` → 共享易失根；不含任何应用前缀。裸 `tmp` 映射
        // 到根目录名 `TMP` 本身；带余段时跳过 `tmp` 与分隔符（余段原样
        // 拼在 `TMP\0` 之后——双 NUL 会造出空段，父解析必失败）。
        let head: &[u8] = if rel.len() > 3 { b"TMP\0" } else { b"TMP" };
        let rest = rel.get(4..).unwrap_or(&[]);
        let total = head.len() + rest.len();
        if total > PATH_MAX {
            return None;
        }
        let depth = 1 + usize::from(!rest.is_empty()) + rest.iter().filter(|&&b| b == 0).count();
        if depth > PATH_DEPTH_MAX {
            return None;
        }
        out[..head.len()].copy_from_slice(head);
        out[head.len()..total].copy_from_slice(rest);
        return Some(&out[..total]);
    }
    let prefix_len = 5 + app_id.len(); // "DATA\0" + app_id
    let total = if rel.is_empty() {
        prefix_len
    } else {
        prefix_len + 1 + rel.len()
    };
    if total > PATH_MAX {
        return None;
    }
    let mut depth = 2usize;
    if !rel.is_empty() {
        depth += 1 + rel.iter().filter(|&&b| b == 0).count();
    }
    if depth > PATH_DEPTH_MAX {
        return None;
    }
    out[..5].copy_from_slice(b"DATA\0");
    out[5..prefix_len].copy_from_slice(app_id);
    if !rel.is_empty() {
        out[prefix_len] = 0;
        out[prefix_len + 1..total].copy_from_slice(rel);
    }
    Some(&out[..total])
}

/// 沙箱面在卷上的保留命名空间：RAM 形 `DATA\0<APP_ID>[\0<rel>]` 映射为
/// `SBX\0<APP_ID>[\0<rel>]`（首段换名，其余原样）。公面夹具可在卷上种
/// 同名公面文件（DATA\0<APP_ID>\0<NAME>），私有面若按 RAM 形回落即会
/// 读到它们——沙箱盲于公面的铁律由保留首段保证；公面对 SBX 前缀的访问
/// 由服务臂守卫拒绝（见 serve 分支）。非 DATA 首段（不会出现）返回 None。
fn fat_scoped<'a>(scoped: &[u8], out: &'a mut [u8]) -> Option<&'a [u8]> {
    const HEAD: usize = 5; // "DATA\0"
    if !scoped.starts_with(b"DATA\0") || scoped.len() < HEAD {
        return None;
    }
    let rest = &scoped[HEAD..];
    let total = 4 + rest.len(); // "SBX\0" + rest
    if total > out.len() {
        return None;
    }
    out[..4].copy_from_slice(b"SBX\0");
    out[4..total].copy_from_slice(rest);
    Some(&out[..total])
}

/// 预建 `/DATA/<APP_ID>` RAM 根。它与卷上对应目录合并，而不遮住卷上子项。
fn ensure_appdata_dir(tree: &mut Tree, app_id: &[u8]) -> u8 {
    // At the shared directory limit mkdir can return ST_FULL even for an
    // existing directory. Reopening an existing identity needs no new slots.
    fn ensure(tree: &mut Tree, path: &[u8]) -> u8 {
        match tree.stat(path) {
            StatRes::Ok(TYPE_DIR, _) => ST_OK,
            StatRes::Ok(..) => ST_BAD,
            StatRes::Noent => tree.mkdir(path),
        }
    }
    let mut p = [0u8; PATH_MAX];
    let Some(dir_path) = rewrite_sandbox_path(app_id, b"", &mut p) else {
        return ST_BAD;
    };
    let status = ensure(tree, b"DATA");
    if status != ST_OK {
        return status;
    }
    ensure(tree, dir_path)
}

fn main() {
    let h = gift2_h();
    let control = gift3_h();
    if h == 0 || control == 0 || h == control {
        // 缺少独立端点 = svcmgr 没走 P6 拓扑（旧归档）——服务无端可听，
        // park 挂起（标记缺失 loud 兜底，不 trap 污染 dump）。
        berry_libc::park();
    }
    let mut tree = Tree::new();
    // C-2 刀 2 段④：/etc/mtab 启动预建（方案 A——RAM 树自建，rootfs.cpio
    // 字节零漂移；mkcpio 加 etc 条目没人消费的装载机制实证见侦察注记）。
    // 消费方 = uu_df 挂载表（uucore `read_fs_list` 开 /proc/self/mountinfo
    // 失败回落 /etc/mtab；行解析 raw[0]=dev_name raw[1]=dir raw[2]=fstype
    // raw[3]=opts——fstype=fat 过 is_dummy/is_remote 全过滤）。一行定值
    // （无时刻输入）；mkdir 失败（帽满）也续走 put——ST_NOENT 静默 = df 无
    // 挂载行，put 返非 OK 打一行诊断（链断级 loud——挂载表面缺失的 smoke
    // 兜底是 DF ok 缺失本身）。
    {
        const MTAB_LINE: &[u8] = b"/dev/root / fat rw 0 0\n";
        if tree.mkdir(b"etc") != berry_fsproto::ST_OK {
            eprintln!("fsmgr: mtab: mkdir etc failed");
        } else if tree.put(b"etc\0mtab", 0, MTAB_LINE) != berry_fsproto::ST_OK {
            eprintln!("fsmgr: mtab: put failed");
        }
    }
    // A-5：FAT 只读层 eager init（vblk 由 svcmgr 预拉且自验已过，此刻必在
    // 服务——FAT init 的首读不会撞服务未起）；blk_h()==0 = 无块设备面，
    // RAM-only 降级续走（init 失败同理，诊断行见 fat.rs）。
    let mut fat: Option<Fat> = fat::init(blk_h());
    // 开机事件环（契约 §6.1 第 24 行 SYS_FS）：文件系统层就绪（FAT 层起好、即将进
    // 服务环）那一刻投一条——本进程由 svcmgr 经 SpawnSpec.boot_role 授予角色；返回
    // 非零一律忽略（无角色 -EACCES、老内核无 0x43 号），零新增串口行。RAM-only 降级
    // 形同投（服务照起，进度条不卡站）。
    let _ = berry_sys::berry_boot_event(0, berry_telface::STAGE_SYS_FS, 0);
    let mut msg = [0u8; 256];
    let mut rep = [0u8; 256];
    // 随行句柄缓冲：收的时候必须给满 8 个位置（通道的句柄帽）——窗口短了
    // 内核回 -EINVAL、消息被推回队头，端点就毒了。
    let mut hs = [0 as Handle; 8];
    // READDIR 一页的装配缓冲（循环外备——每请求新起一页，内容不跨请求）。
    let mut page_names = [0u8; DIR_PAGE_MAX];
    let mut page_ty = [0u8; DIR_PAGE_MAX_CNT];
    let mut sandboxes = [SandboxClient::EMPTY; SANDBOX_MAX];
    let mut sb_len = 0usize;
    const _: () = assert!(SANDBOX_MAX + 2 <= 16); // kernel WAIT_MANY_MAX
    let mut control_alive = true;
    loop {
        // 写事务闲置到点就替主人落盘（闲置落盘刀）：每转一圈看一眼——空转醒来、别的
        // 写者的请求到了，都算。槽空时零开销（不读钟）。
        let mut idle_until: Option<u64> = None;
        if let Some(f) = fat.as_mut() {
            // FAT 落盘欠账（删除面放链没写成、FAT 扇区没写完整）趁醒来补一次：零欠账时
            // 零开销；盘仍不可写就留到下一次。
            f.settle_owed();
            let t = now();
            f.idle_flush(t);
            idle_until = f.idle_deadline();
        }
        let mut nb = msg.len();
        let mut nh = hs.len();
        // Read control first: a busy public client must not starve app launch.
        // Only svcmgr has the other end. A closed control channel never makes
        // the public endpoint an authority and must not spin in wait_many.
        let mut from_control = false;
        if control_alive {
            match berry_channel_recv(control, msg.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh) {
                0 => from_control = true,
                BERRY_ERR_AGAIN => {}
                _ => {
                    control_alive = false;
                    let _ = berry_handle_close(control);
                }
            }
        }
        let s = if from_control {
            0
        } else {
            nb = msg.len();
            nh = hs.len();
            berry_channel_recv(h, msg.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh)
        };
        if s == BERRY_ERR_AGAIN {
            // 先非阻塞扫一遍已登记的 `$appdata` 沙箱通道
            let mut served_sb = false;
            let mut i = 0usize;
            while i < sb_len {
                let mut sb_nb = msg.len();
                let mut sb_nh = hs.len();
                let ss = berry_channel_recv(
                    sandboxes[i].h,
                    msg.as_mut_ptr(),
                    &mut sb_nb,
                    hs.as_mut_ptr(),
                    &mut sb_nh,
                );
                if ss == 0 {
                    let mut id_copy = [0u8; 24];
                    let id_len = sandboxes[i].id_len;
                    id_copy[..id_len].copy_from_slice(&sandboxes[i].id[..id_len]);
                    tree.with_private(|private| serve_sandbox_msg(
                        private,
                        &mut fat,
                        &id_copy[..id_len],
                        &msg[..sb_nb],
                        &hs[..sb_nh],
                        &mut rep,
                        &mut page_names,
                        &mut page_ty,
                    ));
                    served_sb = true;
                    break;
                }
                if ss == BERRY_ERR_AGAIN {
                    i += 1;
                    continue;
                }
                // 沙箱应用退出 / 通道断开：仅注销该沙箱句柄，绝不牵连 fsmgr 主循环。
                let _ = berry_handle_close(sandboxes[i].h);
                sb_len -= 1;
                sandboxes[i] = sandboxes[sb_len];
                sandboxes[sb_len] = SandboxClient::EMPTY;
            }
            if served_sb {
                continue;
            }
            let mut deadline = now() + TIMEOUT_NS;
            if let Some(d) = idle_until {
                deadline = deadline.min(d);
            }
            if sb_len == 0 && !control_alive {
                let mut obs = 0u64;
                let _ = berry_object_wait_one(h, SIGNAL_READABLE, deadline, &mut obs);
            } else {
                let mut whs = [0 as Handle; 2 + SANDBOX_MAX];
                let wsigs = [SIGNAL_READABLE; 2 + SANDBOX_MAX];
                whs[0] = h;
                for j in 0..sb_len {
                    whs[1 + j] = sandboxes[j].h;
                }
                let mut count = 1 + sb_len;
                if control_alive {
                    whs[count] = control;
                    count += 1;
                }
                let mut widx = 0usize;
                let mut obs = 0u64;
                let _ = berry_object_wait_many(
                    whs.as_ptr(),
                    wsigs.as_ptr(),
                    count,
                    deadline,
                    &mut widx,
                    &mut obs,
                );
            }
            continue;
        }
        if s != 0 {
            trap(); // 非 -EAGAIN 错码 = 主通道链断（真死亡面，不重臂）
        }
        // P1-1 txid 回显：先于 parse 单独取（畸形请求的 ST_BAD 应答也要带
        // 请求号——client 收侧按号匹配）；截到 <HDR 取不出 → 0（真请求
        // 永不取 0，错配即弃，client 走诚实超时面）。
        let txid = hdr_txid(&msg[..nb]).unwrap_or(0);
        // 特权控制请求：FORK_SANDBOX 恰 2 句柄 [rep_h, sb_end]；
        // RELEASE_SANDBOX 恰 1 句柄 [rep_h]。两者仅控制端受理。
        if from_control {
            let req = parse_request(&msg[..nb]);
            let expected = match req.as_ref() {
                Some(Req::ForkSandbox { .. }) => 2,
                Some(Req::ReleaseSandbox { .. }) => 1,
                _ => 0,
            };
            if nh != expected {
                if nh >= 1 {
                    if let Some(l) = encode_reply_status(&mut rep, txid, ST_BAD) {
                        send_reply(hs[0], &rep, l);
                    }
                }
                for j in 0..nh {
                    let _ = berry_handle_close(hs[j]);
                }
                continue;
            }
            let rep_h = hs[0];
            let is_fork = matches!(&req, Some(Req::ForkSandbox { .. }));
            let st = match req {
                Some(Req::ForkSandbox { app_id }) => {
                    if txid == 0 {
                        ST_BAD
                    } else if sb_len >= SANDBOX_MAX {
                        ST_FULL
                    } else if sandboxes[..sb_len].iter().any(|slot| slot.fork_txid == txid) {
                        // A fork generation is unique for the boot.  Duplicate
                        // request numbers cannot alias a live endpoint.
                        ST_BAD
                    } else {
                        // Volatile shared root: every boot starts empty (RAM
                        // only, never on the volume).
                        let d_st = tree.with_private(|private| {
                            let t_st = match private.stat(b"TMP") {
                                StatRes::Ok(TYPE_DIR, _) => ST_OK,
                                StatRes::Ok(..) => ST_BAD,
                                StatRes::Noent => private.mkdir(b"TMP"),
                            };
                            if t_st != ST_OK {
                                return t_st;
                            }
                            ensure_appdata_dir(private, app_id)
                        });
                        // Persist the app's directory inside the reserved
                        // SBX namespace on the volume so uppercase 8.3 writes
                        // stage into FAT and a later boot reads them back
                        // through the fallback. The reserved first segment
                        // keeps the private face blind to anything the public
                        // face plants under DATA. Existing directories
                        // (ST_EXISTS) or a missing FAT layer are not errors;
                        // genuine volume failures surface on the first write.
                        if d_st == ST_OK {
                            let mut scoped = [0u8; PATH_MAX];
                            let mut vol = [0u8; PATH_MAX];
                            if let Some(ram) = rewrite_sandbox_path(app_id, b"", &mut scoped) {
                                if let Some(dir) = fat_scoped(ram, &mut vol) {
                                    if let Some(f) = fat.as_mut() {
                                        if let FatStat::Noent = f.stat(b"SBX") {
                                            let _ = f.mkdir(b"SBX");
                                        }
                                        if let FatStat::Noent = f.stat(dir) {
                                            let _ = f.mkdir(dir);
                                        }
                                    }
                                }
                            }
                            if insert_sandbox(
                                &mut sandboxes,
                                &mut sb_len,
                                hs[1],
                                txid,
                                app_id,
                            ) {
                                ST_OK
                            } else {
                                ST_BAD
                            }
                        } else {
                            d_st
                        }
                    }
                }
                Some(Req::ReleaseSandbox { fork_txid }) => {
                    // Invalidate before sending the acknowledgement.  If the
                    // reply gift is lost, a retry sees ST_NOENT while the
                    // endpoint remains dead and the slot is already reusable.
                    match take_sandbox(&mut sandboxes, &mut sb_len, fork_txid) {
                        Some(lease) => {
                            let _ = berry_handle_close(lease.h);
                            ST_OK
                        }
                        None => ST_NOENT,
                    }
                }
                _ => ST_BAD,
            };
            if let Some(l) = encode_reply_status(&mut rep, txid, st) {
                send_reply(rep_h, &rep, l);
            }
            let _ = berry_handle_close(rep_h);
            if is_fork && st != ST_OK {
                let _ = berry_handle_close(hs[1]);
            }
            continue;
        }
        // 随行句柄的形：读请求恰 1 个（应答通道）；写请求（PUT/TRUNC）1 或
        // 2 个（[1] = 写者自身 Process 句柄，认主人死活用；没带 = 主人不明的
        // 写事务，按租期回收——开机手搭的 svcmgr 就是这一种）。不带应答通道的
        // 旧式请求——丢弃、不应答（它也收不到应答）。应答通道在而句柄数不
        // 对（读请求多带、写请求带了三个以上）——回一个 ST_BAD 让它别干等。
        // 两种形都关掉它带来的全部句柄。
        let is_wr = nb > 0 && (msg[0] == berry_fsproto::OP_PUT || msg[0] == berry_fsproto::OP_TRUNC);
        if nh == 0 || nh > if is_wr { 2 } else { 1 } {
            if nh >= 1 {
                if let Some(l) = encode_reply_status(&mut rep, txid, ST_BAD) {
                    send_reply(hs[0], &rep, l);
                }
            }
            for i in 0..nh {
                let _ = berry_handle_close(hs[i]);
            }
            continue;
        }
        let rep_h = hs[0];
        // 读请求与没带主人句柄的写请求取 0（hs 缓冲跨请求复用，hs[1] 里可能是
        // 上一个写请求已关的旧号——句柄号会被内核再发给别人，不能拿去关）。
        let proc_h = if nh == 2 { hs[1] } else { 0 };
        let mut proc_taken = false;
        let req = parse_request(&msg[..nb]);
        // SBX 保留命名空间守卫（公面）：沙箱应用的卷上持久数据落 SBX\0<APP_ID>，
        // 公面客户端不得读写该前缀（私面数据的保密边界——公面回落 FAT 会命中
        // 卷上任意 8.3 路径，守卫先于所有带路径公面请求）。拒 = ST_BAD + 关全部
        // 随行句柄（与句柄数畸形面同流）。
        let reserved = match req.as_ref() {
            Some(r) => match r {
            Req::Put { path, .. }
            | Req::Trunc { path, .. }
            | Req::Get { path, .. }
            | Req::Lookup { path }
            | Req::Mkdir { path }
            | Req::Unlink { path }
            | Req::Readdir { path, .. }
            | Req::Stat { path } => public_reserved(path),
            Req::List | Req::Statfs | Req::ForkSandbox { .. } | Req::ReleaseSandbox { .. } => false,
            },
            None => false,
        };
        if reserved {
            if let Some(l) = encode_reply_status(&mut rep, txid, ST_BAD) {
                send_reply(rep_h, &rep, l);
            }
            let _ = berry_handle_close(rep_h);
            if proc_h != 0 {
                let _ = berry_handle_close(proc_h);
            }
            continue;
        }
        let rep_len: usize = match req {
            Some(Req::Put { path: name, off, data, held }) => {
                // A-6 路由：全大写 8.3 路径且父目录是盘上目录 → FAT 层暂存槽（写事务，
                // 见 fat.rs；2026-12-03 起含子目录里的文件）；其余（小写、父目录不在
                // 盘上的多段路径）RAM 树不变。只有 stage_put 返 Some 时它才接管了
                // proc_h；返 None 或无 FAT 层时 proc_taken 保持 false，由下方统一 close。
                let (st, now) = match fat.as_mut() {
                    Some(f) => match f.stage_put(name, off, data, held, proc_h) {
                        None => (tree.put(name, off, data), f.txn_now(held)),
                        Some((fat::StageRes::Staged, now)) => {
                            proc_taken = true;
                            (berry_fsproto::ST_OK, now)
                        }
                        Some((fat::StageRes::Deny(st), now)) => {
                            proc_taken = true;
                            (st, now)
                        }
                    },
                    None => (tree.put(name, off, data), 0),
                };
                encode_reply_wr(&mut rep, txid, st, now).unwrap_or_else(|| trap())
            }
            Some(Req::Trunc { path: name, size, held }) => {
                // TRUNC = FAT 名的 commit 触发点（bsh fs_put 尾随 TRUNC 恰合：
                // 分片 PUT 累积 → TRUNC(len) 落盘）；RAM 名照旧。
                let (st, now) = match fat.as_mut() {
                    Some(f) => match f.stage_trunc(name, size, held, proc_h) {
                        None => (tree.trunc(name, size), f.txn_now(held)),
                        Some((st, now)) => {
                            proc_taken = true;
                            (st, now)
                        }
                    },
                    None => (tree.trunc(name, size), 0),
                };
                encode_reply_wr(&mut rep, txid, st, now).unwrap_or_else(|| trap())
            }
            Some(Req::Get { path: name, off }) => match tree.read(name, off) {
                // 服务端不变量（fstree read 构造保证）：more=true ⇒ dlen ≥ 1；
                // 编码 None（算术出界）= 服务端 bug → trap（不静默）。
                ReadRes::Win(slice, more) => {
                    encode_reply_get(&mut rep, txid, off, slice, more).unwrap_or_else(|| trap())
                }
                // RAM Miss → FAT 回落（v1 流不变——单段 8.3 名由 name_to_fat11
                // 门自筛进 FAT；刀 3 起多段 NUL 串走 FAT 子目录链读面）。
                ReadRes::Miss => match fat.as_mut().map(|f| f.handle_get(name, off, &mut rep, txid)) {
                    Some(GetRes::Served(n)) => n, // rep 已编码（handle_get 内部落字）
                    Some(GetRes::Full) => encode_reply_status(&mut rep, txid, berry_fsproto::ST_FULL)
                        .unwrap_or_else(|| trap()),
                    Some(GetRes::Bad) => {
                        encode_reply_status(&mut rep, txid, ST_BAD).unwrap_or_else(|| trap())
                    }
                    // FAT 面命中的是目录（单段目录名/多段终段目录）——与
                    // RAM IsDir 同义（刀 3）。
                    Some(GetRes::IsDir) => {
                        encode_reply_status(&mut rep, txid, ST_BAD).unwrap_or_else(|| trap())
                    }
                    // RAM/FAT 双未命中（或 FAT 层缺席）——NOENT。
                    Some(GetRes::Miss) | None => encode_reply_status(
                        &mut rep,
                        txid,
                        berry_fsproto::ST_NOENT,
                    )
                    .unwrap_or_else(|| trap()),
                },
                // 目录不是读面（类型冲突，协议头 v2 注）。
                ReadRes::IsDir => encode_reply_status(&mut rep, txid, ST_BAD).unwrap_or_else(|| trap()),
            },
            Some(req @ (Req::List | Req::Stat { path: b"" })) => Root::Public(fat.as_ref()).reply(
                &tree, &mut rep, txid, req, DirPage::new(&mut page_names, &mut page_ty),
            ),
            // v2 五 op（C-0 刀 2 服务面接树 / 刀 3 FAT 子目录读面）：
            // LOOKUP/STAT 的 RAM Miss 回落 FAT——单段 8.3 面（内存镜像）+
            // 多段子目录链（刀 3，盘上子项表）；READDIR 的 RAM Miss 回落 FAT
            // 目录（刀 3）。写面自 2026-12-03 起落到盘上：全大写 8.3 路径的
            // MKDIR 在 FAT 卷上建真目录（RAM 层已有同名项才留 RAM 语义的
            // ST_EXISTS），UNLINK 在 RAM 未命中后删盘上的文件或空目录。
            Some(Req::Lookup { path: name }) => {
                // 根（空 wire，C-1 刀 5 立法）：RAM 根构造性存在——恒 OK
                //（libc `chdir` 的根定向探针走 STAT，此面供 LOOKUP 根问询）。
                let st = if name.is_empty() {
                    berry_fsproto::ST_OK
                } else {
                    match tree.stat(name) {
                        StatRes::Ok(..) => berry_fsproto::ST_OK,
                        StatRes::Noent => match fat.as_mut().map(|f| f.stat(name)) {
                            Some(FatStat::Ok(..)) => berry_fsproto::ST_OK,
                            Some(FatStat::Bad) => ST_BAD,
                            _ => berry_fsproto::ST_NOENT,
                        },
                    }
                };
                encode_reply_status(&mut rep, txid, st).unwrap_or_else(|| trap())
            }
            Some(Req::Mkdir { path: name }) => {
                // 覆盖层优先：RAM 层已有这条路径（文件或目录）= 已存在；RAM 没有、而这条
                // 路径全大写 8.3 且父目录是盘上的 FAT 目录（或就是根目录）→ 在盘上建
                // （重启不丢）；其余照旧进 RAM 树（小写名、无盘、父目录在 RAM）。
                let st = match tree.stat(name) {
                    StatRes::Ok(..) => berry_fsproto::ST_EXISTS,
                    StatRes::Noent => match fat.as_mut().and_then(|f| f.mkdir(name)) {
                        Some(st) => st,
                        None => tree.mkdir(name),
                    },
                };
                encode_reply_status(&mut rep, txid, st).unwrap_or_else(|| trap())
            }
            Some(Req::Unlink { path: name }) => {
                // 覆盖层优先：先删 RAM 树；RAM 无此名（ST_NOENT）且挂载了 FAT 卷时，
                // 回落 FAT 真删（0xE5 落盘 + 释放簇链）：根目录或子目录里的文件，或空目录
                // （非空目录回 ST_NOEMPTY）；2026-12-03。
                let st = match tree.unlink(name) {
                    berry_fsproto::ST_NOENT => fat
                        .as_mut()
                        .and_then(|f| f.unlink(name, 0))
                        .unwrap_or(berry_fsproto::ST_NOENT),
                    other => other,
                };
                encode_reply_status(&mut rep, txid, st).unwrap_or_else(|| trap())
            }
            Some(Req::Readdir { path: name, start }) => readdir_reply(
                &tree,
                &mut fat,
                &mut rep,
                txid,
                name,
                name,
                start as usize,
                &mut page_names,
                &mut page_ty,
            ),
            Some(Req::Stat { path: name }) => match tree.stat(name) {
                StatRes::Ok(ty, size) => {
                    encode_reply_stat(&mut rep, txid, ty, size).unwrap_or_else(|| trap())
                }
                // 非根 FAT 回落：文件 (TYPE_FILE, size) / 目录 (TYPE_DIR, 0)。
                StatRes::Noent => match fat.as_mut().map(|f| f.stat(name)) {
                    Some(FatStat::Ok(ty, sz)) => {
                        encode_reply_stat(&mut rep, txid, ty, sz).unwrap_or_else(|| trap())
                    }
                    Some(FatStat::Bad) => {
                        encode_reply_status(&mut rep, txid, ST_BAD).unwrap_or_else(|| trap())
                    }
                    _ => encode_reply_status(&mut rep, txid, ST_NOENT).unwrap_or_else(|| trap()),
                },
            },
            // C-2 刀 2：STATFS——卷级几何/空闲真值（df/statfs 面，无路径
            // 参）。无卷（盘缺席/未挂/init 降级 RAM-only）→ ST_NOENT（fat
            // 族无盘语义同款）；RPC 失败/毒化/畸形计数 → ST_BAD（服务不死
            // 纪律：错误分流应答，不自陷）。
            Some(Req::Statfs) => match fat.as_mut().map(|f| f.statfs(&mut rep, txid)) {
                Some(FatStatfs::Served(n)) => n,
                Some(FatStatfs::Bad) => {
                    encode_reply_status(&mut rep, txid, ST_BAD).unwrap_or_else(|| trap())
                }
                None => encode_reply_status(&mut rep, txid, berry_fsproto::ST_NOENT)
                    .unwrap_or_else(|| trap()),
            },
            Some(Req::ForkSandbox { .. }) | Some(Req::ReleaseSandbox { .. }) | None => {
                encode_reply_status(&mut rep, txid, ST_BAD).unwrap_or_else(|| trap())
            }
        };
        send_reply(rep_h, &rep, rep_len);
        // 应答端用完即关（客户端那一端收完也关——两端都关，内核才把这一对
        // 连同队列销毁）；写者句柄没被 Put/Trunc 接管的（畸形请求）也关掉。
        let _ = berry_handle_close(rep_h);
        if !proc_taken && proc_h != 0 {
            let _ = berry_handle_close(proc_h);
        }
    }
}

/// 处理 `$appdata` 沙箱通道的单条请求：私有 RAM 根与卷上 SBX 根均由端点限定，
/// 共享易失的 `tmp` 另走 RAM。根列举不暴露物理前缀、全局根或其他应用数据。
fn serve_sandbox_msg(
    tree: &mut Tree,
    fat: &mut Option<Fat>,
    app_id: &[u8],
    msg: &[u8],
    hs: &[Handle],
    rep: &mut [u8; 256],
    page_names: &mut [u8; DIR_PAGE_MAX],
    page_ty: &mut [u8; DIR_PAGE_MAX_CNT],
) {
    let txid = hdr_txid(msg).unwrap_or(0);
    let is_wr = !msg.is_empty()
        && (msg[0] == berry_fsproto::OP_PUT || msg[0] == berry_fsproto::OP_TRUNC);
    let nh = hs.len();
    if nh == 0 || nh > if is_wr { 2 } else { 1 } {
        if nh >= 1 {
            if let Some(l) = encode_reply_status(rep, txid, ST_BAD) {
                send_reply(hs[0], rep, l);
            }
        }
        for &ch in hs {
            let _ = berry_handle_close(ch);
        }
        return;
    }
    let rep_h = hs[0];
    let proc_h = if nh == 2 { hs[1] } else { 0 };
    let mut proc_taken = false;
    let mut path_buf = [0u8; PATH_MAX];
    let mut fat_buf = [0u8; PATH_MAX];
    // The persistent face: RAM overlay first, FAT staging/fallback under the
    // rewritten per-app prefix (uppercase 8.3 paths stage into the volume, a
    // later boot reads them back). The volatile face (TMP) is RAM-only.
    let rep_len: usize = match parse_request(msg) {
        Some(Req::Put { path, off, data, held }) => {
            // A private endpoint can issue a syntactically valid raw fsproto
            // frame naming another app's physical SBX tree. The SDK rejects
            // its slash spelling early, but fsmgr enforces ownership again at
            // the real IPC boundary and echoes the request txid.
            if cross_domain_write(path, app_id) {
                encode_reply_wr(rep, txid, ST_BAD, 0).unwrap_or_else(|| trap())
            } else {
                match rewrite_sandbox_path(app_id, path, &mut path_buf) {
                Some(scoped) => {
                    let volatile = scoped == b"TMP" || scoped.starts_with(b"TMP\0");
                    let (st, now) = if volatile {
                        (tree.put(scoped, off, data), 0)
                    } else {
                        match (fat.as_mut(), fat_scoped(scoped, &mut fat_buf)) {
                            (Some(f), Some(fscope)) => match f.stage_put(
                                fscope,
                                off,
                                data,
                                held,
                                proc_h,
                            ) {
                                None => (tree.put(scoped, off, data), f.txn_now(held)),
                                Some((fat::StageRes::Staged, now)) => {
                                    proc_taken = true;
                                    (berry_fsproto::ST_OK, now)
                                }
                                Some((fat::StageRes::Deny(st), now)) => {
                                    proc_taken = true;
                                    (st, now)
                                }
                            },
                            (_, _) => (tree.put(scoped, off, data), 0),
                        }
                    };
                    encode_reply_wr(rep, txid, st, now).unwrap_or_else(|| trap())
                }
                None => encode_reply_wr(rep, txid, ST_BAD, 0).unwrap_or_else(|| trap()),
                }
            }
        }
        Some(Req::Trunc { path, size, held }) => {
            if cross_domain_write(path, app_id) {
                encode_reply_wr(rep, txid, ST_BAD, 0).unwrap_or_else(|| trap())
            } else {
                match rewrite_sandbox_path(app_id, path, &mut path_buf) {
                Some(scoped) => {
                    let volatile = scoped == b"TMP" || scoped.starts_with(b"TMP\0");
                    let (st, now) = if volatile {
                        (tree.trunc(scoped, size), 0)
                    } else {
                        match (fat.as_mut(), fat_scoped(scoped, &mut fat_buf)) {
                            (Some(f), Some(fscope)) => {
                                match f.stage_trunc(fscope, size, held, proc_h) {
                                    None => (tree.trunc(scoped, size), f.txn_now(held)),
                                    Some((st, now)) => {
                                        proc_taken = true;
                                        (st, now)
                                    }
                                }
                            }
                            (_, _) => (tree.trunc(scoped, size), 0),
                        }
                    };
                    encode_reply_wr(rep, txid, st, now).unwrap_or_else(|| trap())
                }
                None => encode_reply_wr(rep, txid, ST_BAD, 0).unwrap_or_else(|| trap()),
                }
            }
        }
        Some(Req::Get { path, off }) => match rewrite_sandbox_path(app_id, path, &mut path_buf) {
            Some(scoped) => {
                let volatile = scoped == b"TMP" || scoped.starts_with(b"TMP\0");
                match tree.read(scoped, off) {
                    ReadRes::Win(slice, more) => {
                        encode_reply_get(rep, txid, off, slice, more).unwrap_or_else(|| trap())
                    }
                    ReadRes::Miss if !volatile => {
                        let fscope = fat_scoped(scoped, &mut fat_buf);
                        match fat.as_mut().zip(fscope).map(|(f, fs)| f.handle_get(fs, off, rep, txid)) {
                            Some(GetRes::Served(n)) => n,
                            Some(GetRes::Full) => {
                                encode_reply_status(rep, txid, berry_fsproto::ST_FULL)
                                    .unwrap_or_else(|| trap())
                            }
                            Some(GetRes::Bad) => {
                                encode_reply_status(rep, txid, ST_BAD).unwrap_or_else(|| trap())
                            }
                            Some(GetRes::IsDir) => {
                                encode_reply_status(rep, txid, ST_BAD).unwrap_or_else(|| trap())
                            }
                            Some(GetRes::Miss) | None => encode_reply_status(
                                rep,
                                txid,
                                berry_fsproto::ST_NOENT,
                            )
                            .unwrap_or_else(|| trap()),
                        }
                    }
                    ReadRes::Miss => {
                        encode_reply_status(rep, txid, ST_NOENT).unwrap_or_else(|| trap())
                    }
                    ReadRes::IsDir => {
                        encode_reply_status(rep, txid, ST_BAD).unwrap_or_else(|| trap())
                    }
                }
            }
            None => encode_reply_status(rep, txid, ST_BAD).unwrap_or_else(|| trap()),
        },
        // 必须在重写之前识别空路径；派生时已建好的 RAM 根不应挡住 GET 可读的卷上文件。
        Some(req @ (Req::List | Req::Readdir { path: b"", .. } | Req::Stat { path: b"" })) => {
            let paths = rewrite_sandbox_path(app_id, b"", &mut path_buf)
                .and_then(|ram| fat_scoped(ram, &mut fat_buf).map(|volume| (ram, volume)));
            if let Some((ram, volume)) = paths {
                let root = Root::Private { ram, volume, fat: fat.as_mut() };
                root.reply(tree, rep, txid, req, DirPage::new(page_names, page_ty))
            } else {
                encode_reply_status(rep, txid, ST_BAD).unwrap_or_else(|| trap())
            }
        }
        Some(Req::Lookup { path }) => match rewrite_sandbox_path(app_id, path, &mut path_buf) {
            Some(scoped) => {
                let volatile = scoped == b"TMP" || scoped.starts_with(b"TMP\0");
                let fscope = if volatile { None } else { fat_scoped(scoped, &mut fat_buf) };
                let st = match tree.stat(scoped) {
                    StatRes::Ok(..) => ST_OK,
                    StatRes::Noent if fscope.is_some() => match fat
                        .as_mut()
                        .zip(fscope)
                        .map(|(f, fs)| f.stat(fs))
                    {
                        Some(FatStat::Ok(..)) => ST_OK,
                        Some(FatStat::Bad) => ST_BAD,
                        _ => ST_NOENT,
                    },
                    StatRes::Noent => ST_NOENT,
                };
                encode_reply_status(rep, txid, st).unwrap_or_else(|| trap())
            }
            None => encode_reply_status(rep, txid, ST_BAD).unwrap_or_else(|| trap()),
        },
        Some(Req::Mkdir { path }) => match rewrite_sandbox_path(app_id, path, &mut path_buf) {
            Some(scoped) => {
                let volatile = scoped == b"TMP" || scoped.starts_with(b"TMP\0");
                let fscope = if volatile { None } else { fat_scoped(scoped, &mut fat_buf) };
                let st = match tree.stat(scoped) {
                    StatRes::Ok(..) => ST_EXISTS,
                    StatRes::Noent if fscope.is_some() => {
                        match fat.as_mut().zip(fscope).and_then(|(f, fs)| f.mkdir(fs)) {
                            Some(st) => st,
                            None => tree.mkdir(scoped),
                        }
                    }
                    StatRes::Noent => tree.mkdir(scoped),
                };
                encode_reply_status(rep, txid, st).unwrap_or_else(|| trap())
            }
            None => encode_reply_status(rep, txid, ST_BAD).unwrap_or_else(|| trap()),
        },
        Some(Req::Unlink { path }) => match rewrite_sandbox_path(app_id, path, &mut path_buf) {
            Some(scoped) => {
                let volatile = scoped == b"TMP" || scoped.starts_with(b"TMP\0");
                let fscope = if volatile { None } else { fat_scoped(scoped, &mut fat_buf) };
                let st = match tree.unlink(scoped) {
                    berry_fsproto::ST_NOENT if fscope.is_some() => fat
                        .as_mut()
                        .zip(fscope)
                        .and_then(|(f, fs)| f.unlink(fs, 0))
                        .unwrap_or(berry_fsproto::ST_NOENT),
                    other => other,
                };
                encode_reply_status(rep, txid, st).unwrap_or_else(|| trap())
            }
            None => encode_reply_status(rep, txid, ST_BAD).unwrap_or_else(|| trap()),
        },
        Some(Req::Readdir { path, start }) => {
            match rewrite_sandbox_path(app_id, path, &mut path_buf) {
                Some(scoped) => {
                    let volatile = scoped == b"TMP" || scoped.starts_with(b"TMP\0");
                    if volatile {
                        let mut page = DirPage::new(page_names, page_ty);
                        match tree.readdir_page(scoped, &mut page, start as usize) {
                            ReadDirRes::Page { more } => encode_reply_dir(
                                rep,
                                txid,
                                page.names(),
                                page.types(),
                                more,
                            )
                            .unwrap_or_else(|| trap()),
                            ReadDirRes::NotDir => {
                                encode_reply_status(rep, txid, ST_BAD).unwrap_or_else(|| trap())
                            }
                            ReadDirRes::Noent => {
                                encode_reply_status(rep, txid, ST_NOENT).unwrap_or_else(|| trap())
                            }
                        }
                    } else if let Some(fscope) = fat_scoped(scoped, &mut fat_buf) {
                        readdir_reply(
                            tree,
                            fat,
                            rep,
                            txid,
                            scoped,
                            fscope,
                            start as usize,
                            page_names,
                            page_ty,
                        )
                    } else {
                        // 私有路径映射失败时，绝不拿 RAM 的 DATA 前缀去查公共卷。
                        encode_reply_status(rep, txid, ST_BAD).unwrap_or_else(|| trap())
                    }
                }
                None => encode_reply_status(rep, txid, ST_BAD).unwrap_or_else(|| trap()),
            }
        }
        Some(Req::Stat { path }) => match rewrite_sandbox_path(app_id, path, &mut path_buf) {
            Some(scoped) => {
                let volatile = scoped == b"TMP" || scoped.starts_with(b"TMP\0");
                let fscope = if volatile { None } else { fat_scoped(scoped, &mut fat_buf) };
                match tree.stat(scoped) {
                    StatRes::Ok(ty, sz) => {
                        encode_reply_stat(rep, txid, ty, sz).unwrap_or_else(|| trap())
                    }
                    StatRes::Noent if fscope.is_some() => {
                        match fat.as_mut().zip(fscope).map(|(f, fs)| f.stat(fs)) {
                            Some(FatStat::Ok(ty, sz)) => {
                                encode_reply_stat(rep, txid, ty, sz).unwrap_or_else(|| trap())
                            }
                            Some(FatStat::Bad) => {
                                encode_reply_status(rep, txid, ST_BAD).unwrap_or_else(|| trap())
                            }
                            _ => encode_reply_status(rep, txid, berry_fsproto::ST_NOENT)
                                .unwrap_or_else(|| trap()),
                        }
                    }
                    StatRes::Noent => {
                        encode_reply_status(rep, txid, ST_NOENT).unwrap_or_else(|| trap())
                    }
                }
            }
            None => encode_reply_status(rep, txid, ST_BAD).unwrap_or_else(|| trap()),
        },
        Some(Req::Statfs) => encode_reply_status(rep, txid, ST_NOENT).unwrap_or_else(|| trap()),
        Some(Req::ForkSandbox { .. }) | Some(Req::ReleaseSandbox { .. }) | None => {
            encode_reply_status(rep, txid, ST_BAD).unwrap_or_else(|| trap())
        }
    };
    send_reply(rep_h, rep, rep_len);
    let _ = berry_handle_close(rep_h);
    if proc_h != 0 && !proc_taken {
        let _ = berry_handle_close(proc_h);
    }
}

/// 应答发送（fs 私有应答通道刀：`h` = 请求随行带来的应答端，来自客户
/// 端——它可能已经先死、也可能根本不是能发的通道端）。EBUSY → wait
/// WRITABLE 重臂（客户端一次只有一个在途请求，应答队列恒有空位，此路
/// 是防御）；对端 DEAD 丢掉这条应答即返（client 先死不杀服务——通道令牌
/// 永生刀起的 -EBADSTATE 错误面，分类单源 `classify_send`）；其余错码
/// **同样只丢这一条**——句柄是客户端给的，客户端坏了不该由服务陪葬
/// （请求端 fs_b 自己的断链在 recv 那一步 trap）。调用方负责关句柄。
fn send_reply(h: Handle, rep: &[u8; 256], len: usize) {
    let mut deadline = 0u64;
    loop {
        let s = berry_channel_send(h, rep.as_ptr(), len, core::ptr::null(), 0);
        match classify_send(s) {
            SendOutcome::Queued => return,
            // 对端 DEAD：无人能再收，这条应答无处可投——丢弃即返（本 helper
            // 无随行句柄，无表槽可漏）。
            SendOutcome::PeerGone => return,
            SendOutcome::Fatal(_) => return,
            SendOutcome::Busy => {}
        }
        if deadline == 0 {
            deadline = now() + TIMEOUT_NS;
        }
        let mut obs = 0u64;
        let _ = berry_object_wait_one(h, SIGNAL_WRITABLE, deadline, &mut obs);
        deadline = 0; // 重臂
    }
}

/// now = clock_read（失败 trap——时钟是启动关键原语）。
fn now() -> u64 {
    let mut t = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t) != 0 {
        trap();
    }
    t
}

/// 自陷：读未映射地址 → D-abort(lower) → `user_fault_exit` 只死自己
/// （svcmgr/bsh 同款——链断 loud，`FS ok` 缺失 = smoke FAIL 兜底；
/// fat.rs 经 `crate::trap` 共用）。
#[cold]
pub(crate) fn trap() -> ! {
    // SAFETY: 故意触发的未映射读（0x4000_0000 与用户布局无交集——家族惯例值）。
    unsafe { core::ptr::read_volatile(0x4000_0000usize as *const u64) };
    loop {
        core::hint::spin_loop();
    }
}
