//! guifbd —— GUI-1（M-GUI 首刀）framebuffer 显示服务：V-6 刀 2 后段
//! 挂账收口（fbcon 自绘字形 + 蜂格渲染核的首个真机消费面）。
//!
//! **boot 授能链**（内核 main.rs fb 授能块，A-2 virtio MMIO 窗同模式）：
//! EFI-GOP 命中时 fb 窗（RamfbDxe AllocatePages 产物，普通 DRAM）包成
//! MMIO VMO 插 svcmgr 表第 5 插（`H_FB=0x0001_0005`）；几何五域
//! fb_pa/w/h/stride/fmt 落 40B 匿名 VMO（u64 LE）第 6 插
//! （`H_FBINFO=0x0001_0006`）。svcmgr 预拉段 spawn 本服务：fb 窗经
//! `SpawnSpec::mmio_vmo` 映到固定 [`FB_VA`]（berry-exec 单源），info
//! VMO 经 env 块 extras[0] 随行（libc `gift2_h()`——rootfs_h 同槽别名
//! 惯例）。非 EFI 路（-kernel 无 GOP）svcmgr 探测失败不 spawn——本服务
//! 恒只在 EFI 链存活。
//!
//! **自验三步**（像素读写对拍，非 grep 串口——smoke 断言在标记本身）：
//! ①clear 双相位差分（bg0→抽样==pack(bg0)→bg1→同点复验——防「写没生效
//! 读回恒旧」的 buddy 双写假绿）；②put_str("AB\nCD") 蜂格全对拍（字形
//! 位图逐像素，MSB=最左列——font 模块约定）；③scroll_up(1) 后行移对拍
//! （memmove 路径 + 滚出空行=bg）。全过才 `println!("FBW ok …")`（stdout
//! = console 发端，vblk `VBLK ok` 同款）→ park 挂起（标记缺失 =
//! smoke-image FAIL loud 兜底）。抽样读回走裸指针 `read_volatile`——
//! Fbcon 持有 fb slice 的 &mut 借用，读回须独立通道；ramfb 实为 DRAM，
//! volatile 是 Device 映射语义下的保守保险（零成本）。
//!
//! 段②（console fan-out 上屏）：park 换 **serve 循环**（fsmgr 形态）——
//! 收 console 转发的输出字节流 put_str 上屏（窗口与串口同内容；boot 早期
//! guifbd 未起时的输出丢 = console 侧 best-effort 既定语义）。首条消息到达
//! 一次性自打 `FBSERVE ok`（稳态矩阵打印持续不断 → 首条必达 = 状态谓词
//! 非竞速，4-5a 铁律）；空队 -EAGAIN → wait READABLE 10s 帽**重臂**续睡
//! （console 长静默合法空闲非断链——echo trap-on-timeout 反例见 fsmgr 头
//! 注）；非 -EAGAIN 错码 = 通道链断 trap（boot 定值接线，错即接线 bug，
//! 只死自己 + `FBSERVE ok` 缺失 = smoke FAIL loud 兜底）。
//!
//! 段③（GUI-2 消费侧首刀）：present/hdi 域**服务端真身**——serve 循环
//! 四路（wm→present→hdi→console 确定性轮询，全 EAGAIN 才
//! `berry_object_wait_many` 并等〔wm 面刀起第四路 + n=4——见下方批B 段
//! 复活注〕；deadline = min(下次软 vsync 点,
//! now+10s) **进调用本身**——parked 应答不靠醒后补查，最迟迟答 = 一个
//! 空闲帽；每轮 poll 前重置 nb/nh 容量——漏重置 = 恒 -EINVAL 死循环）。
//! present 六 op v1 = **blit-at-SUBMIT**（处理内同步 damage 裁剪 CPU
//! blit → px() 7 点抽样对拍 vmo_read → present_seq++ → 8B token；无
//! pending 帧状态机——squash/DISCARDED/SUBMIT_F_UNSQUASHABLE = 死路径
//! 留异步后端刀，永不判弃即合规）；credits = 在途未 RELEASE 别名数 ≤2
//! （满 → ST_FULL 1B 烘焙线）；「无 damage 不提交」两条 ST_BAD 立法
//! （K>0∧FULL 同设 / K=0∧无 FULL）；**一切拒收面 close 已随行迁入的
//! handle**（send 即 take，不 close 即泄漏）。hdi 五 op 退化形：
//! REG_VBLANK 存 event、VBLANK_WAIT park 到软 vsync 点（周期查
//! `mod panel` 档位表——刀1 率通路，旧 SOFT_VSYNC_NS 私常量废除
//! 合成 ts_ns；已 parked 再来 = ST_BUSY）、PREPARE 槽记账 + 空置 fence、
//! COMMIT 记账、PANEL_CAPS 应答档位表与当前档——deadline 到点 = 应答
//! parked + 信号 event（`1<<32` 用户
//! 半位——客户端同位等待契约，bsh/bench1 家族默认）。console 路**恒同步
//! 直写**不变（FULL 纯记账：console_full_n++ + 共享 present_seq 谱系，
//! 不占 credits 不发 token——误入 vsync 排队呈现 = 文本路 +16.67ms/
//! 队深打满/屏显冻结，立法禁入）。首个 gfx 帧呈现一次性 `GFXF ok n=`
//! （∧ 抽样全过 ∧ console_full_n≥1——FBW ok 回流自身 pipe 的结构保证）。
//! 全部服务状态**静态定容**（token 环/held 表/hdi 槽表/行弹舱——guifbd
//! 是 berry-libc musl 程序有堆，静态定容 = 工程选择非纪律）；**零唤醒
//! 不变量**：无未决请求 = 无主动 send（IDLE 面结构先行——ADR #53，能耗
//! 代理断言挂 GUI-6）。
//!
//! **B1-b+c（显示与加速体系 02 号 §3.2/§6，双后端刀）**：本模块自
//! `src/main.rs` 零重排迁入（lib/bin 双面化——main.rs 薄壳 + 本件 guest
//! 面，gui-inputd 先例）。新增三件：
//!
//! 1. **boot 交接**（`main` 首步）：svcmgr 预拉本服务后把 virtio-mmio 窗
//!    映进子空间 `VIRTIO_MMIO_VA`（`ChildHandles::hv`——`mmio_vmo` 单窗
//!    槽恒归 fb 窗〔ramfb 红线的构造保证〕，第二窗走父侧后映射，02 号
//!    §7「mmio 扫描面 handle 需求」的解法），经 stdin 通道发单字节交接
//!    （'w' = 窗已映）。首 syscall = 读该字节——**读窗先于交接 = 序保证**
//!    （未映 VA 先读 = D-abort 杀服务）。旧 svcmgr（feeder EOF）/交接破缺
//!    → Ramfb 缺省安全。
//! 2. **后端分派**：交接 'w' → 扫 32 槽找 did=16（vprobe 形态，S1 实录
//!    §2.2）——找到 → vgpu 后端（初始化链 + 帧提交钩子 + `FB ok vgpu`
//!    标记）；没找到 → **Ramfb 零漂移**（b1bc 迁移期形态：现役路径逐字
//!    节不变、无设备相无新输出无新 syscall 面〔交接读除外，零可见差〕；
//!    波3 批B 起带裁剪/缓存/重放为两后端等价的新功能面〔ramfb 相同执
//!    法、BANDC/BANDR 新输出〕——红线现行语义 = vgpu 钩子面 None 恒短
//!    路零开销）。
//! 3. **vgpu 后端**（[`Vgpu`]）：初始化链 = INIT_SEQ 四命令（GET_DISPLAY_INFO
//!    → CREATE_2D → ATTACH_BACKING → SET_SCANOUT——纯面提交序钉板）；资源
//!    backing = **fb 窗同一物理段**（RamDxe AllocatePages 连续 DRAM——
//!    blit/蜂格/Fbcon 写路径零改动，ramfb 与 vgpu 双设备同屏一致）；
//!    传输 = berry-virtio split ring + INDIRECT 描述符（QEMU 侧 `indirect_desc`
//!    默认 on，S1 §2.1）——控制队列命令/响应同步对（QEMU 2D 全命令即答，
//!    used ring 收割即背压，02 号 §3.1）。
//! 4. **v2（per-rect flush + 异步发车——12 号 §4.3 排刀）**：帧提交从
//!    「全帧对 × cmd_sync 同步等」升格为 [`Vgpu::submit_frame`] 批形——
//!    SUBMIT damage 矩形集（wire 已在席，v1 收到即弃的接线收口）裁剪后
//!    逐矩形 TRANSFER_TO_HOST_2D（offset = y×stride+x×4）+ 单 FLUSH 包络
//!    （协议 FLUSH 恰一矩形、无 N-rect 数组形——Linux `virtgpu_plane.c`
//!    包络同构；合并挂 v3）；全帧形保留为回退路径（console 路 Fbcon 零
//!    脏区上报/init 首推/SUBMIT FULL）。发车/回执拆分：发车 = publish
//!    全批 + 单次门铃不等回执；回执 = [`Vgpu::reap`] 下帧发车前收（2-deep
//!    ——上帧设备处理与本帧 CPU 工作重叠；FLUSH 头置 FLAG_FENCE，QEMU 2D
//!    即答路径回执回显 fence_id 作批身份正向锚）。ramfb 红线零漂移：本段
//!    （B1-b/c vgpu 迁移块）全部改动在 vgpu 分支内；批B 起带缓存/带重放
//!    是两后端等价的新功能面（ramfb 相照跑缓存 seed 与重放——属设计内
//!    行为变更非漂移，见下方批B 段与笔记）。
//!
//! **波3 批B（guifbd 带合成 v1）**：带缓存/带重放 + surface 分类（lib
//! `classify_surface` 六档）驱动裁剪 / 带缓存双写（bounce 同拍抄录 + 补
//! 不透明键 0xFF——guifbd blit 是无透明语义的原样字节拷，已呈现即不透
//! 明；批C 真 ARGB 生产者落地时由该刀翻转补键规则）/ 带重放（CPU blit
//! 毕、vgpu 钩子前，SERVICE→SYSTEM 序，A==0 跳写）；带缓存 boot 一次性
//! 堆分配（`band_cache_bytes` 门 = 4MiB 堆 − 256KiB 保留额〔留给 fbinfo 页与
//! 开机面〕，失败禁用带面零回归——**绝不能入
//! Srv/栈：guifbd 栈仅 32KiB**）。标记 `BANDC ok` / `BANDR ok` 各恰一次
//! （one-shot latch）。wm 客户端面曾**收线**（批B 对抗审查 CONFIRMED：
//! dup(WMD_CLI_DUP) 与 launcher/gfxdemo/[ui] apps 同属一条 ChannelEnd，
//! wmd 应答无相关性 ID、单 FIFO 先 recv 者得，双消费者应答互截——交接
//! 已撤回，快照恒空 = 一切 wid 按 AppCompat 保守档、带集 = fallback 底
//! 带）；wm 订阅私有通道 RPC 面刀（2026-11-18）已**复活**该面：svcmgr
//! 代发 WM_SUBSCRIBE 后经交接对投 'm'+订阅者事件通道 cli 端，guifbd 即
//! 该私有通道唯一客户端（「单 wm 客户端」前提结构性恢复），Table 通知
//! 驱动 TABLE_GET 异步拉表、快照真值接入 classify/plan_bands（WinBand/
//! WinApp/Hidden 档随表激活）、`WMSUB ok` 首快照真值接入拍 latch——
//! 因果与合同见 plan .agents/plans/2026-11-17-wm订阅私有通道RPC面.md。

use berry_exec::{FB_VA, VIRTIO_MMIO_SLOTS, VIRTIO_MMIO_STRIDE, VIRTIO_MMIO_VA};
use berry_policy::{clamp_refresh_hz, read_tier_projection, TierProjection};
use berry_bootlog::FOLLOW_V2_HDR_BYTES;
use berry_confont as confont;
use berry_fbcon::render::{Fbcon, PixelFormat};
use berry_guiproto as gp;
use berry_libc::io::{gift2_h, gift3_h, hdi_srv_h, present_srv_h, read, self_proc_h, stdin_h};
use berry_sys::{
    berry_channel_recv, berry_channel_send, berry_clock_read, berry_event_create,
    berry_handle_close, berry_object_signal, berry_object_wait_many, berry_object_wait_one,
    berry_thread_sleep, berry_vmo_commit, berry_vmo_create, berry_vmo_get_phys, berry_vmo_get_size,
    berry_vmo_read, berry_vmo_write, classify_send, Handle, BERRY_ERR_AGAIN, BERRY_ERR_BUSY,
    BERRY_ERR_TIMEDOUT, CLOCK_MONOTONIC, SIGNAL_READABLE, SIGNAL_WRITABLE, SendOutcome,
};
// B1-b/c：协议 crate（九命令 encode/parse——B1-a 冻结）+ 传输 crate
// （RingLayout/publish/used + mmio 表 + INDIRECT 位——vblk 先例）+ 本 crate
// lib 纯面（分派/链构造/提交序——host 钉板）。
use berry_gpuproto as vgp;
use berry_virtio as vio;
use guifbd::{
    attach_entry, await_verdict, backend_from_handoff, band_cache_bytes, band_cache_rows,
    band_ink_bit, band_replay_plan, batch_resps_ok, chain_put, class_reads_table, classify_surface,
    compose_row_u32, fg_app_count, fg_edge_to_edge_ink, frame_flush_batch, ink_rgb_for,
    pack_ink_px, plan_band_carve, plan_bands, plan_targets, point_in_any, rects_clip_into,
    replay_rows_u32, table_lagging, under_cov_clear, under_cov_full, under_cov_set, AwaitVerdict,
    Backend, BandCarve, BandPlan, ChainEnt, ClipScratch, SurfaceClass, ACMD_OFF, ACMD_SZ,
    AIND_OFF, ARESP_OFF, BAND_ROWS_MIN, BAND_SLOTS, CHAIN_MAX, CLIP_OUT_MAX, CMD_OFF, DMA_BUF_OFF,
    DMA_RING_OFF, FLUSH_RECT_MAX, FRAME_CMD_MAX, IND_OFF, RESP_CAP, RESP_OFF, UNDER_COV_WORDS,
};
// 开机双模式（契约 2026-11-30）：splash 开机面（bootface）与 verbose 文字面
// （bootlog）——纯面与胶水都在 lib 的两个模块里，本文件只做接线。
use guifbd::bootface::{blend_px, boot_over, ns_to_ms, DirtyRects, FbInfo, Phase, Reveal as RevealStep, Splash};
use guifbd::bootlog::{BootLog, StopWhy, LINE_OFF, LINE_ON};
use berry_progface::State as ShaperState;

/// 批矩形帽互钉：lib 批形状常量 = wire damage 帽（两 crate 均冻结——值
/// 漂移即编译炸响，防线在编译期非运行期）。
const _: () = assert!(gp::DAMAGE_MAX == FLUSH_RECT_MAX);

// 带缓存门所依的堆容量与 berry-libc 实堆连死（两处真源）：lib `BAND_CACHE_HEAP` 在宿主测试面
// 只能钉数值（berry-libc 按目标门控、宿主拿不到），本模块只在 musl 构建里编——berry-libc 换档
// （heap-4m → 别的）而不改 lib 即构建红。门 = 堆 − 保留额，门等于整堆时 1920 宽的 verbose 文字面
// 起不来（2026-12-01）。
const _: () = assert!(guifbd::BAND_CACHE_HEAP == berry_libc::alloc::HEAP_SIZE);
// 保留额账里 op=8 跟随缓冲那一项（lib 宿主测试按 berry-bootlog
// `FOLLOW_V2_HDR_BYTES + KLOG_BUF_DATA` 算）与胶水真值同数：glue 的
// `KLOG_BUF_LEN` 漂了这里先红。
const _: () = assert!(guifbd::bootlog::KLOG_BUF_LEN
    == FOLLOW_V2_HDR_BYTES + guifbd::bootlog::KLOG_BUF_DATA);
const _: () = assert!(guifbd::bootlog::KLOG_DATA_MAX == 16 * 16 * 1024);

// 链接种子（fsmgr 同款）：rlib/LTO 按需保留——无引用则 berry-libc 的 crt0
// （含 `_start`）不进链接；`#[used]` 防死码消除。
#[used]
static CRT0_SEED: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

// —— 段③ 常量（软 vsync / serve 帽 / 信号位 / 定容帽）——

/// boot 率域解析（活设备半件——刷新率体系规范 §13「按概念迁移不按文件
/// 形态」）：档位周期表单源已迁 `gp::softpanel::TIERS`（刀2，host 可测
/// 纯核），本侧只留**语义层校验落值 + loud 回退**：Tiered 表内直取，
/// 表外/0 回退 60 + 诊断行（规范 §4-1；旧内核 48B 零页域同路回退）；
/// FreeRange 钳 1..=480 后单点换算（0 同归 60——缺省语义不分模型）。
fn boot_panel_tier(cfg: &gp::softpanel::PanelCfg, boot_hz: u16) -> (u16, u64) {
    let hz0 = if boot_hz == 0 { 60 } else { boot_hz };
    match cfg.model {
        gp::RATE_MODEL_FREERANGE => {
            let q = gp::softpanel::freerange_quantize(hz0);
            (q, gp::softpanel::period_of(q))
        }
        _ => match gp::softpanel::resolve(hz0) {
            Some((hz, p)) => (hz, p),
            None => {
                eprintln!("guifbd: panel hz={} not in tiers, fallback 60", hz0);
                (60, gp::softpanel::period_of(60))
            }
        },
    }
}
/// serve 空闲并等帽：wait_many deadline 外层上界（合法空闲非死线——到点
/// 重臂续等；真断链面 = recv 非 -EAGAIN 错码，照 trap）。
const IDLE_CAP_NS: u64 = 10 * 1_000_000_000;
/// 应答 send -EBUSY 重臂帽（gui-inputd `SEND_REARM_NS` 同款）。
const SEND_REARM_NS: u64 = 10 * 1_000_000_000;
/// wm 'm' 交接等待帽（AwaitHandle 态终界）。**必须 > svcmgr 代发全窗**
/// （BLKD_REPLY_CAP=60s + 投递余量——对抗审查 CONFIRMED：10s 帽下 ack
/// 落 (10,60]s 窗时 svcmgr 投递「成功」而本端已 Disabled——svcmgr 侧
/// loud 被绕过 + 订阅 handle 令牌滞死端泄漏 + wmd 订阅槽烧死；70s 钉
/// 「guifbd 禁用恒晚于 svcmgr 放弃」后，迟到面只剩 svcmgr loud 先行的
/// 真失败路）。帽到 = 代发失败/未达面——close stdin + Disabled loud 一
/// 次降级（快照恒 fallback 真值，WMSUB 门缺失交 smoke 兜底）。
const WM_AWAIT_CAP_NS: u64 = 70 * 1_000_000_000;
/// vblank event 信号位（用户半默认位——跨进程契约：客户端 REG_VBLANK 前
/// 自建 event 并在同位等待；bsh/bench1 家族先例，不登记内核
/// USER_SIGNAL_BITS——用户私有位无内核模板面）。
const VBLANK_SIG: u64 = 1 << 32;
/// token 环深（FRAME_CALLBACK 校验窗口——单客户端 v1 足够覆盖在途 8 帧）。
const TOKEN_RING: usize = 8;
// 波3-件② 系统面 surface_id marker（0xFFFF）单源已收 lib.rs `SYS_SURFACE_ID`
//（批B 接线：分类入 lib `classify_surface`，本模块不再持有本地副本）。

/// 行弹舱帽（= ramfb stride 800×4；启动门执法——越帽说明几何非 ramfb
/// 基线，blit 行弹越界 = 未定义行为，宁可不起服务）。
// 行弹舱：≥ 1280×4（16:9 桌面）；1920×4 同帽可容。
const ROW_BOUNCE_MAX: usize = 16384;
/// SUBMIT 抽样点数（全落 damage 并集内——A5-b）。
const SAMPLE_N: usize = 7;
/// present 域 credits 帽（= [`gp::CREDITS_MAX`]，usize 面给 held 定容）。
const CREDITS: usize = gp::CREDITS_MAX as usize;
/// hdi 域槽帽（= [`gp::HDI_SLOTS_MAX`]，usize 面给槽表定容）。
const SLOTS: usize = gp::HDI_SLOTS_MAX as usize;
/// A8 内容节拍窗（呈现面折稳态内容 hz 的窗口——500ms 平衡响应与稳态判据）。
const CC_WINDOW_NS: u64 = 500 * 1_000_000;
/// A8 成窗最少帧数（<3 帧 = 窗太稀不折——防间歇抖动误报内容率）。
const CC_MIN_N: u32 = 3;
/// console 文本色（自验收的 bg1 黑/白字延续——段② 语义零变化）。
const CON_FG: (u8, u8, u8) = (0xFF, 0xFF, 0xFF);
const CON_BG: (u8, u8, u8) = (0x00, 0x00, 0x00);

// —— 契约 C6 新鲜度暂缓（2026-11-27 GUI 根修第一轮）——
// 窗表是「通知到了再异步拉」的快照：wmd 建窗先广播 Table 事件再答 CREATE，
// 应用拿到 wid 时事件早已在订阅通道里、guifbd 也早排过它；新窗首帧 SUBMIT 这一拍
// 快照里还没有它的现实主因是「拉表在途」（wmd 慢应答）——首帧比建窗晚 34 到 91 ms
// 才到，拉表往返一般 1 ms 上下，平时走不到；另一形是通知恰在本拍 wm 排水**之后**
// 才到（窄窗）。对「wid 不在快照」的提交先暂缓（不上屏也不丢），表应答到手即重分类。
// 暂缓**只在表确实可能滞后时续等**（三个条件任一成立：已排到 Table 通知
// 还没发拉表〔dirty〕、拉表在途〔inflight〕、帧入途后还没过完一轮 wm 排水
// 〔grace——覆盖「事件在通道里、本拍还没排到」那一拍；只在 `tick_latch` 用，入途拍
// 的门不传它，见 S10〕）；三者皆无 = 快照就是通道里的全部真相，wid 仍不在表 = 窗不存在
// → 当场按 Hidden 呈现，不占在途槽、不压别人的帧（窗被销而进程仍在渲染的形——每帧都走
// 到这里，续等会把 present 单飞事务占满、启动器 8 秒帽到 fail→park；驳斥者 a6）。
// 帽 500 ms 只是 wmd 不应答时的保险，正常形等不到它。
/// 暂缓帽（帽到仍不在表 = Hidden；实测等待见 `guifbd: await-table` 行）。
const AWAIT_TABLE_CAP_NS: u64 = 500 * 1_000_000;
/// 暂缓期复查步长（表应答到达由 wait 集叫醒，步长只是兜底）。
const AWAIT_TABLE_STEP_NS: u64 = 2 * 1_000_000;
/// 开机面自证两行的等待量（纳秒）：揭幕收尾后等 DESKTOP 终态记录入账的上限。
const PROOF_WAIT_NS: u64 = 800 * 1_000_000;
// —— 契约 S10 表新鲜度门（2026-11-27 GUI 根修第二轮后半 PR-1）——
// 上面那条暂缓只护「wid 不在表」的帧；「wid 在表、表却已经旧了」原先没有防护：应用关掉之后 wmd 广播
// Table，启动器查表、重画、提交整帧；显示服务的拉表往返（TABLE_GET 发出到快照应答）如果比启动器的
// 这一拍长（诊断镜像实测：通知到 → 发拉表 +0.6 ms → 启动器整帧入显示服务时拉表仍在途、快照仍是销窗前
// 那张 → 快照应答 +13.7 ms；集成镜像 int-02 竖屏八开扫掠八次里一次），启动器整帧就按旧表算遮挡集——
// 刚被销掉的应用窗还在遮挡集里，内容带整段被裁掉，屏上留着应用的旧画面。
// 门的不变量：**显示服务拿遮挡集裁任何一帧的时候，手里的表不旧于该帧入队之前 wmd 已经发布的表。**
// 落地：入途拍表可能滞后（lib `table_lagging`）且这一帧的分类要看表（lib `class_reads_table`）→
// 帧照常收下、token 照常应答，只走暂缓管线（`await_table`，与 C6 同一条路）：`tick_latch` 每拍按
// lib `await_verdict` 裁，表新鲜即按新快照呈现、帽到（同 `AWAIT_TABLE_CAP_NS`）拿手里的表呈现。
// **不许改成「表不新鲜就不收 present 面」**：wmd 中继 present 请求是阻塞的（gui-wmd relay 模块头，
// 应答不归 wmd 不回 serve），显示服务扣着一条中继请求不应答，wmd 就排不到它的 TABLE_GET——
// 互等到帽到点。**不变量第二条：拉表请求须先于 token 应答发出。**客户端拿到 token 紧随其后的是
// FRAME_CALLBACK，经 wmd 中继到显示服务（这一帧没呈现就 park 在这里）；拉表请求若排在 token
// 应答之后，中继先占住 wmd，wmd 排不到 TABLE_GET——扣住的帧等表就是等 wmd、wmd 在等这一帧。
// 拉表请求先发，wmd 每轮顶的 sweep_evt 就先答表、再去中继 FRAME_CALLBACK。同理**入途帧到 latch 拍
// 不再过门**：入途拍已过门，入途拍之后表只会更新、不会更旧，按入途拍的表呈现已满足不变量。
// 服务环 wm 排 present 之前：通道里已有的通知先排到、拉表先发出。服务环「wm 排水 EAGAIN → present
// 收帧」之间若被抢占，通知恰好落在那一次排水的 EAGAIN 之后、启动器的整帧已经进了 present 通道——
// 入途拍看到的 dirty/inflight 都是 0，这一拍仍会被当成表新鲜。所以 `poll_present` 收到 SUBMIT 之后、
// 处理之前**再排一遍 wm 事件通道**（非阻塞 recv，只在 Active 态）：这条 SUBMIT 入队之前 wmd 已发布的
// 通知此时必在通道里，排到 Table 通知即 dirty、门扣住，并**当场 `wm_pull`**（非阻塞 send，dirty 且
// 没有在途拉表才发）——再排一遍只排水不发拉表的话，答完 token 到回环顶 `wm_pull` 之间若显示服务被
// 抢占，启动器紧随 token 的 FRAME_CALLBACK 会经 wmd 中继先到并 park，wmd 排不到显示服务的
// TABLE_GET，互等到 500 ms 帽、TakeCap 拿销窗前的旧表呈现，整帧按旧表裁（工装实测：门扣住的帧答完
// token 后让出 2 ms，三靴 36 张关窗后截屏 10 张旧画面，门扣住的 16 次全走 why=cap 566 到 570 ms；
// 拉表先发后同工装三靴 36 张零旧画面，门扣 18 次全走 why=gate 3.8 到 5.3 ms）；拉表请求先于 token
// 应答进 wmd 队列，这一拍被抢占也只是一条先到的 TABLE_GET 等着它。多排到了东西就先走一拍 `tick_latch`
// （快照应答可能已把在途帧裁成空集并置为即拍——PR-2——先让它按原序呈现，再处理手里的 SUBMIT，与
// 服务环「wm 排 present 之前」同序）。每次 SUBMIT 多一次非阻塞 recv，排到通知多一次非阻塞 send，
// 不阻塞、不等；表新鲜时零可见差异。残余（未造形、未验）：这里的 `wm_pull` 若撞 EBUSY（wmd 侧通道
// 满）留拍到回环顶重试，那一拍若又被中继占住，同一条互等仍到帽——通道每轮回环顶排空，撞满要先有
// 一串通知在排水之后同一瞬挤进来。
/// `guifbd: wid gone` 行帽：窗已摘或已隐藏的在途帧，表到手那一拍当场按空集呈现（PR-2）；相机 10 fps
/// 在窗被销之后每秒十帧，靴内很快用尽。
const DIAG_GONE_LINES: u32 = 32;
/// P5 COMMIT 面在诊断行里的 surface_id 标记（wire 无 surface 域）。
const SID_P5: u32 = u32::MAX;
// —— 提交路径诊断行帽（有帽不刷屏；系统面前若干帧逐帧、非系统面前若干帧
// 逐帧、每个非系统面帧之后跟看若干帧系统面——回答「应用帧之后谁又写了屏」）——
const DIAG_SYS_FRAMES: u32 = 24;
const DIAG_APP_FRAMES: u32 = 96;
const DIAG_AFTER_APP: u32 = 12;
const DIAG_TABLE_UPDATES: u32 = 24;
/// `guifbd: await-table` 行帽（每次暂缓的收尾打一行；窗被销而进程仍渲染的
/// 形每帧一行，不加帽 67 秒 132 行——驳斥者 a6）。
const DIAG_AWAIT_LINES: u32 = 16;
/// `await-table … why=gate` 单独行帽：表新鲜度门扣住的帧是本轮主修，不能被上面那顶与
/// `why=fresh` 共用的帽淹没（相机在前台时 `why=fresh` 一秒内就用完 16 行，之后门扣住的
/// 帧在串口上不可见——读码驳斥者 P3）。gate 行从这顶帽走，不占 `DIAG_AWAIT_LINES`。
const DIAG_GATE_LINES: u32 = 8;
/// `PANELARB stop` / `PANELARB resume` 证据行合计帽：这两行按仲裁裁决逐帧打，
/// 动画应用（相机 10 fps）每帧各一行——GUI 根修第二轮实测相机在前台的一靴
/// 170 秒里 4465 行、占整靴串口七成以上。帽满即静默，仲裁裁决与调度不变；
/// `PANELARB sw` / `keep` / `lfc` / `nog` / `rej` 是变更触发行，不在帽内。
const DIAG_ARB_LINES: u32 = 96;

/// 抽样读单像素（界内坐标）——裸指针 `read_volatile`，见模块头（避开
/// Fbcon 的 slice 借用）。
fn px(stride: usize, x: usize, y: usize) -> u32 {
    let off = y * stride + x * 4;
    // SAFETY: FB_VA 映射幅 = ceil_page(stride×h)（boot create_mmio 双页
    // 对齐执法）；调用点全部来自 boot info VMO 的几何界内坐标。
    unsafe { core::ptr::read_volatile((FB_VA as usize + off) as *const u32) }
}

/// 兼容档带几何（AppCompat 裁剪 + [`Srv::band_replan`] fallback 底带共此）。两条带的高与
/// launcher 建带窗、桌面画态同一个真源 `berry_guiproto::display_spec`（2026-12-03 横屏适配；
/// 此前这里与 launcher 各写一份常量互指）：真机档竖屏 117/135px、横屏 72/120px、调试档 44/44px。
/// band_bot 两处都在用（fallback 底带高、APP 主体的导航带常量）。
/// wm 面接入后带集以窗表里的状态栏窗与导航带窗为准（[`plan_bands`]）。
fn band_geometry(w: usize, h: usize) -> (usize, usize) {
    let spec = berry_guiproto::display_spec(w as u32, h as u32);
    (spec.status_h() as usize, spec.nav_h() as usize)
}

/// 快照表项零值（WmFace 定容数组初始化——count 前缀外恒零，非语义面）。
fn wm_entry_zero() -> gp::WmEntry {
    gp::WmEntry {
        id: 0,
        parent: 0,
        group: 0,
        x: 0,
        y: 0,
        w: 0,
        h: 0,
        layer: 0,
        z: 0,
        flags: 0,
    }
}

/// 诊断行拼片的定长字节写手（`core::fmt::Write` 对 `&mut [u8]` 没有直接
/// 实现——只有 `&mut W where W: Write` 的泛型实现——自带一个；无堆）。
struct ByteBuf<'a> {
    buf: &'a mut [u8],
    n: usize,
}

impl core::fmt::Write for ByteBuf<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.n + s.len();
        if end > self.buf.len() {
            return Err(core::fmt::Error);
        }
        self.buf[self.n..end].copy_from_slice(s.as_bytes());
        self.n = end;
        Ok(())
    }
}

/// 诊断行拼片：把「槽号 类型:x,y+w+h 」写进定长字节缓冲，返回写入字节数。
fn write_rect(out: &mut [u8], slot: usize, tag: &str, r: &gp::Rect) -> usize {
    use core::fmt::Write as _;
    let mut w = ByteBuf { buf: out, n: 0 };
    let _ = write!(w, "{}{}:{},{}+{}+{} ", slot, tag, r.x, r.y, r.w, r.h);
    w.n
}

/// 蜂格全对拍：字形 confont::GLYPH_H×8 位图逐像素（bit = glyph[y] & (0x80>>x)，
/// MSB=最左列）——期望值与 Fbcon::put_char 同一编码路径（pack(fg/bg)）。
fn cell_ok(stride: usize, fmt: PixelFormat, col: usize, row: usize, ch: u8,
           fg: (u8, u8, u8), bg: (u8, u8, u8)) -> bool {
    let g = match confont::ascii(ch) {
        Some(g) => g,
        None => return false,
    };
    for y in 0..confont::GLYPH_H {
        for x in 0..8 {
            let want = if g[y] & (0x80 >> x) != 0 {
                fmt.pack(fg.0, fg.1, fg.2)
            } else {
                fmt.pack(bg.0, bg.1, bg.2)
            };
            if px(stride, col * 8 + x, row * confont::GLYPH_H + y) != want {
                return false;
            }
        }
    }
    true
}

/// 单调钟现值（失败 = clock 面断链，loud）。
fn now_ns() -> u64 {
    let mut t = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t) != 0 {
        trap();
    }
    t
}

/// fb 窗字节切片（开机面绘制器 `Renderer` 的入参面）。SAFETY: 与 `px()`/
/// blit 的裸写同款——Fbcon 持有的 `&mut` 借用与裸指针读写并存是本文件既有
/// 形制（ramfb DRAM、单线程独占、调用点不在 Fbcon 方法内）；长度 = 跨距×高
/// （与 main 的 fb 切片同源构造）。
fn fb_bytes(stride: usize, h: usize) -> &'static mut [u8] {
    unsafe { core::slice::from_raw_parts_mut(FB_VA as *mut u8, stride * h) }
}

/// fb 窗像素切片（verbose 文字面画家的入参面；跨距按像素）。SAFETY: 同
/// [`fb_bytes`]；FB_VA 页对齐、跨距是 4 的倍数（packed 执法），u32 对齐成立。
fn fb_pixels(stride: usize, h: usize) -> &'static mut [u32] {
    unsafe { core::slice::from_raw_parts_mut(FB_VA as *mut u32, (stride / 4) * h) }
}

/// 帧缓冲写自验三步（FBW；只在生产形旗为假时跑——开机双模式契约 §8）：
/// ①clear 双相位差分（bg0→抽样==pack(bg0)→bg1→同点复验——防「写没生效
/// 读回恒旧」的 buddy 双写假绿）；②put_str("AB\nCD") 蜂格全对拍（字形
/// 位图逐像素，MSB=最左列——font 模块约定）；③scroll_up(1) 后行移对拍
/// （memmove 路径 + 滚出空行=bg）。全过才打 `FBW ok w= h= cells=x`
/// （stdout = console 发端，vblk `VBLK ok` 同款）。任一步失败 park。
fn fbw(con: &mut Fbcon, w: usize, h: usize, stride: usize, fmt: PixelFormat) {
    let bg0 = (0x00u8, 0x00u8, 0x80u8); // 深蓝
    let bg1 = (0x00u8, 0x00u8, 0x00u8); // 黑
    let fg = (0xFFu8, 0xFFu8, 0xFFu8); // 白
    let (cw, chh) = (con.cols() * 8, con.rows() * 16);
    let pts = [
        (1usize, 1usize), (cw - 2, 1), (1, chh - 2), (cw - 2, chh - 2),
        (cw / 2, chh / 2), (cw / 4, chh / 4), (3 * cw / 4, 3 * chh / 4),
    ];
    // ① clear 双相位差分。
    con.clear(bg0);
    for &(x, y) in &pts {
        if px(stride, x, y) != fmt.pack(bg0.0, bg0.1, bg0.2) {
            eprintln!("guifbd: fill phase0 mismatch @{},{}", x, y);
            berry_libc::park();
        }
    }
    con.clear(bg1);
    for &(x, y) in &pts {
        if px(stride, x, y) != fmt.pack(bg1.0, bg1.1, bg1.2) {
            eprintln!("guifbd: fill phase1 mismatch @{},{}", x, y);
            berry_libc::park();
        }
    }
    // ② put_str 蜂格全对拍（glyph blit 路径）：A(0,0) B(1,0) '\n'→C(0,1) D(1,1)。
    con.put_str("AB\nCD", fg, bg1);
    for (col, row, ch) in [(0usize, 0usize, b'A'), (1, 0, b'B'), (0, 1, b'C'), (1, 1, b'D')] {
        if !cell_ok(stride, fmt, col, row, ch, fg, bg1) {
            eprintln!("guifbd: glyph cell mismatch '{}' @{},{}", ch as char, col, row);
            berry_libc::park();
        }
    }
    // ③ scroll_up(1)：原次行上移对拍（滚出空行 = 最近 bg = bg1）。
    con.scroll_up(1);
    if !cell_ok(stride, fmt, 0, 0, b'C', fg, bg1) || !cell_ok(stride, fmt, 1, 0, b'D', fg, bg1) {
        eprintln!("guifbd: scroll mismatch");
        berry_libc::park();
    }
    println!("FBW ok w={} h={} cells={}x{}", w, h, con.cols(), con.rows());
}

/// 应答 send（无随行 handle 面；EBUSY → wait WRITABLE 重臂重验，绝不
/// 空转——gui-inputd `send_rep` 同款；对端 DEAD 丢掉这条应答即返——
/// client 先死不杀服务，分类单源 `classify_send`；其余错码自陷）。
fn send_rep(h: Handle, rep: &[u8]) {
    loop {
        let s = berry_channel_send(h, rep.as_ptr(), rep.len(), core::ptr::null(), 0);
        match classify_send(s) {
            SendOutcome::Queued => return,
            // 对端 DEAD：无人能再收，应答丢弃即返（自陷 = 单个死 client
            // 杀死常驻服务）。
            SendOutcome::PeerGone => return,
            SendOutcome::Fatal(_) => {
                println!("guifbd: send 失败 {}", s);
                trap();
            }
            SendOutcome::Busy => {}
        }
        let mut obs = 0u64;
        let _ = berry_object_wait_one(h, SIGNAL_WRITABLE, now_ns() + SEND_REARM_NS, &mut obs);
        // 到点未通走下一轮 send 重验（obs 不作判据——重验循环兜底）
    }
}

/// 应答 send（随行 handle 面——RELEASE 归还别名 / PREPARE 递 fence：
/// handle 随应答迁回客户端表）。
fn send_rep_handles(h: Handle, rep: &[u8], hs: &[Handle]) {
    loop {
        let s = berry_channel_send(h, rep.as_ptr(), rep.len(), hs.as_ptr(), hs.len());
        match classify_send(s) {
            SendOutcome::Queued => return,
            // 对端 DEAD：内核判 DEAD **先于** take——随行句柄仍在**本表**
            //（归还别名已从 held 表摘出、fence 是新建件，别处不再持有），
            // 不逐个 close 即泄漏表槽；收完即返，不自陷。
            SendOutcome::PeerGone => {
                close_all(hs);
                return;
            }
            SendOutcome::Fatal(_) => {
                println!("guifbd: send 失败 {}", s);
                trap();
            }
            SendOutcome::Busy => {}
        }
        let mut obs = 0u64;
        let _ = berry_object_wait_one(h, SIGNAL_WRITABLE, now_ns() + SEND_REARM_NS, &mut obs);
    }
}

/// 1B 状态应答（非 OK 烘焙线 + VOTE/POWER_MODE/REG_VBLANK/COMMIT 成功形）。
fn st_rep(h: Handle, st: u8) {
    let mut out = [0u8; 1];
    let n = gp::encode_status_rep(&mut out, st);
    send_rep(h, &out[..n]);
}

/// close 请求随行迁入的全部 handle（拒收公共出口——坏客户端不得杀服务，
/// close 失败忽略）。
fn close_all(hs: &[Handle]) {
    for &h in hs {
        let _ = berry_handle_close(h);
    }
}

/// 刀3 决策源证据行标（小写——串口可 grep 面）。
fn arb_src_label(s: gp::arbiter::Src) -> &'static str {
    match s {
        gp::arbiter::Src::Vote => "vote",
        gp::arbiter::Src::Dwell => "dwell",
        gp::arbiter::Src::Boost => "boost",
        gp::arbiter::Src::Dim => "dim",
        gp::arbiter::Src::Platform => "platform",
        gp::arbiter::Src::Fallback => "fallback",
        gp::arbiter::Src::TierCap => "tier-cap",
        gp::arbiter::Src::Lfc => "lfc",
    }
}

/// hdi PREPARE 槽（记账面——v1 COMMIT 不触碰 VMO 内容，别名只存不读）。
#[derive(Clone, Copy)]
struct Slot {
    vmo: Handle, // 0 = 空槽
    w: u32,
    h: u32,
    stride: u32,
    /// 最近 COMMIT target（0 = 尽快）——纯记账，排队呈现留异步后端刀。
    commit_target: u64,
}

/// wm 私有通道三态（无 Subscribing 中间态——订阅由 svcmgr wmsub 代发
/// 〔wmd arm Ok 路静默窗，gui-wmd subscribe 应答的 cli 端经 guifbd 交接
/// 对随 'm' 投递〕，guifbd 只收不发 WM_SUBSCRIBE）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum WmPrivState {
    /// 等 'm' 交接（serve 循环非阻塞收 stdin；10s 帽到 → Disabled）。
    AwaitHandle,
    /// 已接订阅者事件通道：drain 通知/应答 + dirty 拉表。
    Active,
    /// 终态降级（帽到/畸形/防御面）——无臂；快照冻结在最后真值（从未
    /// 接入 = 恒空，classify 全归 AppCompat、带集 = fallback 底带）。
    Disabled,
}

/// wm 表跟随面（私有通道 RPC 版——批B 收线面复活）：svcmgr 代发
/// WM_SUBSCRIBE 后经 guifbd 交接对（stdin 通道）投 'm'+订阅者事件通道
/// cli 端，本服务即该通道唯一客户端——「单 wm 客户端」前提结构性成立，
/// 批B 共享队列双消费者互截面（dup(WMD_CLI_DUP) 应答互截）不复存在
/// （史与因果：plan .agents/plans/2026-11-17-wm订阅私有通道RPC面.md）。
/// Table 通知驱动 TABLE_GET 异步拉表（单飞 inflight 门）；快照真值接入
/// classify/plan_bands——WinBand/WinApp/Hidden 档随表激活；`WMSUB ok`
/// 首快照真值接入拍 latch 恰一次（count=0 空表也算面活，打点属主在
/// guifbd）。
struct WmFace {
    /// 快照表（前 count 项有效；首快照接入前恒空）。
    entries: [gp::WmEntry; gp::WM_WINDOWS_MAX],
    count: usize,
    /// 订阅者事件通道 cli 端（Active 起；随 'm' 交接迁入，持全四权直接
    /// 收发）。
    evt: Handle,
    state: WmPrivState,
    /// 已接入快照的表版本（Table(v) ≠ version → dirty；wmd 恒发 ≥1）。
    version: u32,
    /// TABLE_GET 已发未答（单飞门——至多一请求在途；应答全量真值幂等，
    /// 迟到应答照接）。
    get_inflight: bool,
    /// 表已脏待拉（'m' 接入拍 + Table 通知拍置位；应答拍/发送拍清）。
    dirty: bool,
    /// AwaitHandle 10s 帽（Srv::new 起算，绝对 ns）。
    await_deadline_ns: u64,
    /// `WMSUB ok` one-shot latch。
    wmsub_latched: bool,
    /// 畸形/错误应答 loud 一次位（不刷屏；下拍 Table 通知再臂自愈）。
    bad_rep_loud: bool,
    /// 最近有效 Configure/DisplayMetrics（仅可观测状态；不改变合成/输入）。
    metrics: guifbd::WmMetricsState,
}

/// 刀6 P2 在途帧（深度 1 管线——SUBMIT 记帧、latch 拍呈现；spec §7-P2：
/// 帧呈现于 ≤ target_present_ns 的最大拍点，latch 已过 = 即时呈现的迟到
/// 诚实形）。`token == 0` = P5 COMMIT 面（无回执域——COMMIT wire 无 token
/// 位，呈现证据 = vblank 拍 + 一次性 `P5C ok` 行）。
struct PendingFrame {
    feedback_target: u64,
    token: u32,
    /// SUBMIT 随行 buffer 别名（已入 held——latch 呈现后归 RELEASE 面）/
    /// P5 面 = 槽 VMO（服务端持有，不入 held；别名生命周期挂槽，blit
    /// 失败不 close）。
    vmo: Handle,
    full: bool,
    /// damage 快照（rects 从 SUBMIT 消息拷出——消息缓冲复用）。
    rects: [gp::Rect; gp::DAMAGE_MAX],
    rect_count: usize,
    /// 波3 批B 带合成面：surface 分类（lib `classify_surface` 七档——SUBMIT
    /// 入途时按本地快照分类随行；P5 面 = InternalRefresh）——latch 呈现时
    /// 随行进 blit_and_sample 共尾。
    class: SurfaceClass,
    /// wire surface_id（P5 面 = [`SID_P5`]）：C6 暂缓期重分类与诊断行用。
    surface_id: u32,
    /// latch 拍点（绝对 ns；serve deadline min 臂 + 到点即呈现）。
    latch_ns: u64,
    /// UNSQUASHABLE 位（新 P2 到席时不可压弃——ST_BUSY 挡新帧）。
    unsquashable: bool,
    /// C6/S10 暂缓位：wid 不在旧快照（C6），或入途拍表可能滞后而这一帧的分类要看表（S10 表新鲜度门）
    /// ——latch 前每拍裁决，表新鲜即放行；帽到仍不新鲜按手里的表呈现、仍不在表按 Hidden 呈现。
    await_table: bool,
    /// 暂缓是因为表新鲜度门（入途拍分类已知、只是表可能滞后）：诊断行 `why=gate`；C6 的 wid 查表形为 false。
    held_gate: bool,
    /// 暂缓期下次复查拍（serve deadline 臂——步长 [`AWAIT_TABLE_STEP_NS`]）。
    await_chk_ns: u64,
    /// 暂缓帽（绝对 ns）。
    await_until_ns: u64,
    /// 入途宽限：置 1 起到下一轮 `poll_wm` 走完才清——「Table 事件在本拍 wm 排水
    /// 之后才进通道」的那一拍里快照还没来得及变。
    await_grace: u8,
}

/// 段③ 服务状态（全静态定容——见模块头⑧注；无堆分配、无生长面）。
struct Srv<'a> {
    con: Fbcon<'a>,
    console_text: guifbd::ConsoleText,
    w: usize,
    h: usize,
    stride: usize,
    /// fb 像素格式（打包两层合成墨色 `ink_px` 用——与 `con` 同源）。
    fmt: PixelFormat,
    // —— present 域 ——
    /// 呈现谱系序（SUBMIT 与 console **共享抬高**——FRAME_CALLBACK 应答
    /// 禁断言精确值，A2-b）。
    present_seq: u32,
    /// token 单调源（1 起；0 = 环槽空哨兵）。
    submit_seq: u32,
    /// token 环（刀4 P3：呈现回执五元组覆盖最旧——FRAME_CALLBACK 与
    /// FRAME_TIMING 两查询面共源；`frame_token == 0` = 环槽空哨兵）。
    tokens: [gp::FrameTimingRep; TOKEN_RING],
    /// A10 预告锚：最近一次非零 `target_present_ns`（0 = 未见——间隔密
    /// 集判定只在连续非零目标间做）。
    last_hint_target_ns: u64,
    /// 在途别名表（credits = len；RELEASE 全量归还清零）。
    held: [(u32, Handle); CREDITS],
    held_n: usize,
    /// 刀3 仲裁器（§6：票簿 + A 规则裁决纯核——panel 是执行面，arb 是决
    /// 策面；VOTE/POWER_MODE 旧记账字段收编于此）。
    arb: gp::arbiter::Arbiter,
    // —— hdi 域（软 vsync）——
    /// 软面板拍点状态机（刀2 §5：FREE 零扰动 / DET 虚拟钟 / 故障旋钮；
    /// hz·period·模式·点序单源在此——旧 panel_hz/panel_period_ns/vb_seq
    /// 三字段收编）。
    panel: gp::softpanel::SoftPanel,
    /// 下次软 vsync 点（`vb_scheduled` 时有效；调度面值——DET 态上报
    /// ts 走虚拟钟，此值只管 serve 环何时醒）。
    vb_next_ns: u64,
    /// 有点在案（REG_VBLANK 使能 ∧/∨ parked wait——wait_many deadline
    /// 的 min 臂来源）。
    vb_scheduled: bool,
    vb_armed: bool,
    /// REG_VBLANK 存量 event（0 = 无）。
    vb_ev: Handle,
    vb_parked: bool,
    /// parked VBLANK_WAIT 的应答通道。
    vb_park_ch: Handle,
    /// parked 形态：false = VBLANK_WAIT 16B（GOLDEN 钉板面）/ true =
    /// OP_VBLANK_TIMING 24B 三元组（刀2 事件面——两 op 共用单车位）。
    vb_park_timing: bool,
    slots: [Slot; SLOTS],
    // —— 刀6 P2/P5/P6 呈现管线 ——
    /// 在途帧（深度 1；P1 即时呈现 = latch 已过的退化特例——同管线同码）。
    pending: Option<PendingFrame>,
    /// parked FRAME_CALLBACK（P2：应答须待 latch 呈现——单客户端单车位）。
    cb_park: Option<Handle>,
    cb_park_token: u32,
    /// parked RELEASE_WAIT（P2：在途帧持别名未呈现前不归还——防 latch 前
    /// 客户端覆写缓冲撕裂；呈现后随应答全量归还）。
    rel_park: Option<Handle>,
    /// P6 最近扫描墙钟（0 = 未扫描——自刷新重扫窗锚）。
    p6_last_scan_ns: u64,
    /// A8 内容节拍窗锚（0 = 窗未开；呈现面量稳态内容 hz）。
    cc_start_ns: u64,
    cc_n: u32,
    /// A8 上一已报 k（变更才打证据行；u32::MAX = 未见过）。
    cc_last_k: u32,
    /// P5 首呈现一次性证据行位。
    p5c_seen: bool,
    // —— 标记 / console 记账 ——
    served: bool,
    gfxf: bool,
    console_full_n: u64,
    /// GUI 模式：console 只记账/串口，不上屏（防测试/日志盖桌面）。
    gui: bool,
    /// Read-only runtime tier projection. Effects are consumed by the
    /// present/animation scheduler; raw caps never enter this service.
    tier: TierProjection,
    /// B1-b：vgpu 后端实例（None = ramfb 单后端——现役路径）。console/
    /// SUBMIT 写路径后的全帧 TRANSFER+FLUSH 钩子面（ramfb 相恒短路）。
    vgpu: Option<Vgpu>,
    /// SUBMIT 行弹舱（vmo_read 行读出 → 直写 fb；帽 = ROW_BOUNCE_MAX）。
    bounce: [u8; ROW_BOUNCE_MAX],
    // —— 波3 批B：wm 快照持有者 + 带缓存/带重放 ——
    /// wm 表跟随面（私有通道版——见 `WmFace` 注；Disabled/未接入 = 快照
    /// 恒空，wid 全归 AppCompat）。
    wm: WmFace,
    #[cfg(feature = "frame-probe")]
    probe_remaining: u8,
    frame_tx: Handle,
    watch_level_stamp: Option<u64>,
    watch_timeouts: u32,
    frame_feedback: berry_pwproto::frame::Producer,
    feedback_visible: bool,
    /// 当前带集（`plan_bands` 产物——双调用点：boot 拍 fallback 底带起步
    /// + 快照接入拍随真值重算）。
    bands: [Option<BandPlan>; BAND_SLOTS],
    /// 带缓存（boot 一次性堆分配——Box::leak 常驻段，绝不能入 Srv/栈
    /// 32KiB；None = 带面禁用：裁剪与现网行为不变，仅无缓存/重放）。
    band_cache: Option<&'static mut [u32]>,
    /// plan_bands warn loud 一次位（超带高/带数帽）。
    band_warn_loud: bool,
    /// `BANDC ok` one-shot latch（带缓存首 seed——任一槽 ≥1 行恰一次）。
    bandc_latched: bool,
    /// `BANDR ok n=` one-shot latch（首重放写数 ≥1 恰一次）。
    bandr_latched: bool,
    // —— 提交路径诊断面（有帽；GUI 根修第一轮加，常驻可观测）——
    /// 系统面逐帧行余量 / 非系统面逐帧行余量 / 跟看余量 / 表更新逐项行余量 /
    /// 暂缓收尾行余量。
    diag_sys: u32,
    diag_app: u32,
    diag_after: u32,
    diag_tbl: u32,
    diag_await: u32,
    /// `await-table … why=gate` 单独行余额（帽 `DIAG_GATE_LINES`，不占 `diag_await`）。
    diag_gate: u32,
    /// `PANELARB stop`/`resume` 证据行余额（帽 `DIAG_ARB_LINES`）。
    diag_arb: u32,
    /// 裁剪越帽 loud 一次位 / 回退路认不出桌面自窗 loud 一次位 / 回退路在用（无桌面旗标）loud 一次位。
    diag_overflow_loud: bool,
    desk_loud: bool,
    desk_heur_loud: bool,
    // —— 窗已摘的在途帧当场空集呈现（第二轮后半 PR-2）与带缓存按帧宽分档（PR-3）——
    /// `guifbd: wid gone` 行余量。
    diag_gone: u32,
    /// 带缓存每槽行数（按帧宽分档，lib `band_cache_rows`；缓存禁用 = 0）——行下标 ≥ 它的带行不进缓存。
    band_rows: usize,
    /// 带窗高过缓存行帽 loud 一次位（那一槽只靠遮挡集、不重放）。
    band_rows_loud: bool,
    // —— 带区两层合成（系统栏与安全区规范 v1.0 第四节；band_cache == None 时整体短路）——
    /// 带缓存尾段重划（`plan_band_carve` 产物——随 `band_replan` 更新）。
    carve: [Option<BandCarve>; BAND_SLOTS],
    /// 每带槽的墨色位（`WM_BAR_F_STATUS_DARK_INK` / `WM_BAR_F_NAV_DARK_INK`，随 `band_replan` 更新）。
    band_ink_bits: [u8; BAND_SLOTS],
    /// 每槽应用底层覆盖位图（`BAND_H_CAP = 225` 行 → 4 个 u64；整带宽度写满该行才置 1）。
    under_cov: [[u64; UNDER_COV_WORDS]; BAND_SLOTS],
    /// 每槽应用底层是否就绪（全带行自上次清零以来均被当前前台铺到边应用整行写过）。
    under_ok: [bool; BAND_SLOTS],
    /// 当前前台铺到边应用 `(wid, ink_bits)`（来自最新快照 `fg_edge_to_edge_ink`）。
    fg_e2e: Option<(u32, u8)>,
    /// 每槽两层划不下 loud 一次位图（bit i = 槽 i 已响）。
    e2e_carve_loud: u8,
    /// 每槽首次 `under_ok` 就绪行已打位图（bit i = 槽 i 已打）。
    e2e_ready_loud: u8,
    // —— 开机双模式（契约 2026-11-30）：splash 开机面 / verbose 文字面 / 桌面揭幕 ——
    /// splash 开机面（`Some` = 已起面；关闭后 `is_closed()`）。揭幕中由
    /// `reveal` 驱动，常规 tick 让位。
    splash: Option<Splash>,
    /// verbose 文字面（`Some` = 已起面；停绘后 `active()` 假）。
    blog: Option<BootLog>,
    /// 桌面揭幕状态机（启动器首个 SysFace 全帧 SUBMIT 到达起、末步原样 blit
    /// 止；`Some` 期间 FRAME_CALLBACK/RELEASE_WAIT 照 P2 停车）。
    reveal: Option<RevealRun>,
    /// 揭幕混合源读失败 loud 一次位。
    blend_loud: bool,
    /// 开机面自证两行待打（揭幕收尾置位；读到 DESKTOP 终态记录或到点后打、清位）。
    proof_pending: bool,
    /// 自证行最晚打印时刻（纳秒；减去等待量即揭幕收尾时刻）。
    proof_due_ns: u64,
}

/// 桌面揭幕在途（纯步进 `RevealStep` + 被扣的那一帧）。
struct RevealRun {
    step: RevealStep,
    frame: PendingFrame,
}

/// 栈面守卫（编译期）：`Srv` 整个住在 main 的栈帧里（栈 48 KiB = svcmgr
/// `stack_pages: 12`；bounce 占 16 KiB），开机面三件（`Splash` 约 0.4 KiB、
/// `BootLog` 约 0.15 KiB、`RevealRun` 约 0.2 KiB）加进来后仍须 ≤ 24 KiB——
/// 余量留给 blit 的裁剪工作区（约 2 KiB）与消息缓冲（256 B）等嵌套帧。
const _: () = assert!(core::mem::size_of::<Srv>() <= 24 * 1024);

impl<'a> Srv<'a> {
    fn new(
        con: Fbcon<'a>,
        w: usize,
        h: usize,
        stride: usize,
        fmt: PixelFormat,
        gui: bool,
        tier: TierProjection,
        vgpu: Option<Vgpu>,
        cfg: gp::softpanel::PanelCfg,
        boot_hz: u16,
        band_cache: Option<&'static mut [u32]>,
        splash: Option<Splash>,
        blog: Option<BootLog>,
    ) -> Self {
        // 语义层校验/回退先走（loud 诊断行在 boot_panel_tier），SoftPanel
        // 构造内自查表落周期——period 首值不外传；仲裁器同 boot 档起（A11
        // 无票缺省 = 平台表达档）。
        let (panel_hz, _) = boot_panel_tier(&cfg, boot_hz);
        let receipt_cap = match (tier.max_refresh_hz, tier.target_fps_cap) {
            (0, cap) | (cap, 0) => cap,
            (refresh, fps) => refresh.min(fps),
        };
        let hz = clamp_refresh_hz(panel_hz, receipt_cap);
        let mut arb = gp::arbiter::Arbiter::new(&cfg, hz);
        // Seed the arbiter with the same receipt generation used for the boot
        // panel rate.  Subsequent generations are picked up from the existing
        // serve-loop tick; no new transport or wake source is introduced.
        if let Some(update) = arb.apply_tier_projection(
            tier.receipt.gen,
            tier.max_refresh_hz,
            tier.target_fps_cap,
            0,
        ) {
            if update.cap_hz != 0 && update.source_hz > update.cap_hz {
                println!("eco: panelarb cap={} src={}", update.cap_hz, update.source_hz);
            }
        }
        // 带缓存每槽行数由分配到的长度反推（lib `band_cache_bytes` = w × 行帽 × 4 × 槽数）。
        let band_rows = band_cache.as_ref().map_or(0, |c| c.len() / (w * BAND_SLOTS));
        let mut srv = Srv {
            con,
            console_text: Default::default(),
            w,
            h,
            stride,
            fmt,
            present_seq: 0,
            submit_seq: 0,
            tokens: [gp::FrameTimingRep {
                frame_token: 0,
                presented_ns: 0,
                seq: 0,
                refresh_ns: 0,
                flags: 0,
            }; TOKEN_RING],
            last_hint_target_ns: 0,
            held: [(0, 0); CREDITS],
            held_n: 0,
            arb,
            panel: gp::softpanel::SoftPanel::new(cfg, hz),
            vb_next_ns: 0,
            vb_scheduled: false,
            vb_armed: false,
            vb_ev: 0,
            vb_parked: false,
            vb_park_ch: 0,
            vb_park_timing: false,
            slots: [Slot { vmo: 0, w: 0, h: 0, stride: 0, commit_target: 0 }; SLOTS],
            pending: None,
            cb_park: None,
            cb_park_token: 0,
            rel_park: None,
            p6_last_scan_ns: 0,
            cc_start_ns: 0,
            cc_n: 0,
            cc_last_k: u32::MAX,
            p5c_seen: false,
            served: false,
            gfxf: false,
            console_full_n: 0,
            gui,
            tier,
            vgpu,
            bounce: [0; ROW_BOUNCE_MAX],
            // wm 面：AwaitHandle 起步（'m'+订阅者 cli 端由 svcmgr boot 走查
            // 窗投递交接——poll_wm 臂接收），10s 帽同拍起算；带集 = fallback
            // 底带（band_replan boot 拍——快照接入拍重算是双调用点之二）；
            // 缓存 None 时双写/重放全短路（带面禁用零回归）。
            #[cfg(feature = "frame-probe")]
            probe_remaining: 3,
            frame_tx: 0,
            watch_level_stamp: None,
            watch_timeouts: 0,
            frame_feedback: Default::default(),
            feedback_visible: false,
            wm: WmFace {
                entries: [wm_entry_zero(); gp::WM_WINDOWS_MAX],
                count: 0,
                evt: 0,
                state: WmPrivState::AwaitHandle,
                version: 0,
                get_inflight: false,
                dirty: false,
                await_deadline_ns: now_ns() + WM_AWAIT_CAP_NS,
                wmsub_latched: false,
                bad_rep_loud: false,
                metrics: guifbd::WmMetricsState::EMPTY,
            },
            bands: [None; BAND_SLOTS],
            band_cache,
            band_warn_loud: false,
            bandc_latched: false,
            bandr_latched: false,
            diag_sys: DIAG_SYS_FRAMES,
            diag_app: DIAG_APP_FRAMES,
            diag_after: 0,
            diag_tbl: DIAG_TABLE_UPDATES,
            diag_await: DIAG_AWAIT_LINES,
            diag_gate: DIAG_GATE_LINES,
            diag_arb: DIAG_ARB_LINES,
            diag_overflow_loud: false,
            desk_loud: false,
            desk_heur_loud: false,
            diag_gone: DIAG_GONE_LINES,
            band_rows,
            band_rows_loud: false,
            carve: [None; BAND_SLOTS],
            band_ink_bits: [0; BAND_SLOTS],
            under_cov: [[0; UNDER_COV_WORDS]; BAND_SLOTS],
            under_ok: [false; BAND_SLOTS],
            fg_e2e: None,
            e2e_carve_loud: 0,
            e2e_ready_loud: 0,
            splash,
            blog,
            reveal: None,
            blend_loud: false,
            proof_pending: false,
            proof_due_ns: 0,
        };
        // boot 拍落带集（fallback 底带起步——快照真值接入拍〔wm_drain〕
        // 重算是 band_replan 双调用点之二；窗口期 WinApp 重放可能读到旧
        // 窗带像素，v1 接受——下次 SysFace/WinBand 提交 A 位恒写覆盖自愈）。
        srv.band_replan();
        srv
    }

    /// 软 vsync 排点（无点在案时；REG_VBLANK 使能 / parked wait 共用）。
    /// per_frame 形态 no-op：拍 = 扫描（latch/p6_rescan），周期点名不排
    /// ——vb_scheduled/vb_next_ns 仅周期形态有意义（误排不撤 = deadline
    /// 挂过去点自旋）。
    fn vsync_schedule(&mut self) {
        if self.panel.per_frame() || self.watch_asleep() {
            return;
        }
        if !self.vb_scheduled {
            self.vb_next_ns = now_ns() + self.panel.period_ns();
            self.vb_scheduled = true;
        }
    }

    /// 软 vsync 到点检查（每轮回环顶）：拍点过软面板裁决（刀2 §5 事件面）
    /// ——投递点应答 parked wait（16B/24B 按停车形态）+ 信号 REG_VBLANK
    /// event；丢帧 = 不投递（parked 留座、不信号——面板拍点在、seq 消耗，
    /// 客户端见跳号 = 诚实丢帧信号）。FREE 态名义点追赶跳过已过点（不
    /// 补偿积压 vsync，跳过点不耗 seq——现状不变量）；DET 态每醒恰一点
    ///（虚拟钟墙钟无关，追赶会引墙钟依赖破 T2 回放）。armed∧parked∧在途
    /// 帧三空后撤点（零唤醒不变量回位——P2 在途帧须拍驱动）。
    fn tick_vsync(&mut self) {
        // Existing serve-loop budget: consume a new TierReceipt generation
        // before processing this frame. No extra waiter or polling loop is
        // introduced, and duplicate generations are ignored by the arbiter.
        self.refresh_tier_projection();
        if self.panel.per_frame() {
            self.p6_rescan();
            return;
        }
        if !self.vb_scheduled {
            return;
        }
        let t = now_ns();
        if t < self.vb_next_ns {
            return;
        }
        let point = self.vb_next_ns; // 名义点 = FREE 合成 ts（clock 口径）
        if let Some(tick) = self.panel.on_point(point) {
            self.deliver_tick(&tick);
        }
        let p = self.panel.period_ns();
        let mut next = if self.panel.catchup() {
            point + p
        } else {
            t + p
        };
        if self.panel.catchup() {
            while next <= t {
                next += p;
            }
        }
        self.vb_next_ns = next;
        // 刀3 拍后裁决（A5 streak 随拍积；armed/parked/在途全空的末拍 =
        // quiet=true → A7 停帧判拍；boost 窗内禁停——quiet 汇拢面）。
        let d = self.arb.on_tick(point, self.quiet_now(point));
        self.arb_exec(d);
        if !self.vb_armed && !self.vb_parked && self.pending.is_none() {
            self.vb_scheduled = false;
        }
    }

    /// 拍点投递共尾（周期拍 / P6 扫描拍 / 自刷新重扫共尾）：应答 parked
    /// wait（16B/24B 按停车形态）+ 信号 REG_VBLANK event。
    fn deliver_tick(&mut self, tick: &gp::VblankTimingRep) {
        if self.vb_parked {
            // 停车形态分应答：16B GOLDEN 面（VBLANK_WAIT）/ 24B 三元组
            //（OP_VBLANK_TIMING）——同一拍点同一载荷两形。
            let mut out = [0u8; 24];
            let n = if self.vb_park_timing {
                gp::encode_vblank_timing_rep(&mut out, tick)
            } else {
                gp::encode_vblank_rep(
                    &mut out,
                    &gp::VblankRep { seq: tick.seq as u32, ts_ns: tick.ts_ns },
                )
            };
            send_rep(self.vb_park_ch, &out[..n]);
            self.vb_parked = false;
        }
        if self.vb_armed {
            // 持有客户端 event 的迁移别名（SIGNAL 权随行）——脉冲形
            // clear+set 同位：周期信号每点重置可观察。
            let _ = berry_object_signal(self.vb_ev, VBLANK_SIG, VBLANK_SIG);
        }
    }

    /// P6 自刷新重扫：per_frame 形态下听众在席（armed/parked）而无一帧
    /// 内容时，max_interval 窗（1Hz）到点重扫维持 tick 流——真实自刷新
    /// 硬件不可观测，仿真面仅保 vblank 订阅者不断流；零听众不排（零唤醒
    /// 优先）。周期拍路径（tick_vsync 主体）在 per_frame 形态下不排点——
    /// 拍 = 扫描（latch_fire / 此处），节奏逐帧随内容。
    fn p6_rescan(&mut self) {
        if self.p6_last_scan_ns == 0 || (!self.vb_armed && !self.vb_parked) {
            return;
        }
        let t = now_ns();
        let rescan_at = self.p6_last_scan_ns.saturating_add(self.panel.max_interval_ns());
        if t < rescan_at {
            return;
        }
        // ts = 名义重扫点（自刷新硬件按自身节拍，宿主迟到醒只是观察晚——
        // 与周期拍名义点同语义）：墙钟直通会把 K1 唤醒尾（p99≈16.7ms）灌
        // 进 park 残差统计（k4t 2ms / k6h 高刷门在 per_frame 形态假红）。
        // p6_last_scan_ns 同步推进名义值 → 重扫流 = 恒 1Hz 网格。
        if let Some(tick) = self.panel.on_scan(rescan_at) {
            self.deliver_tick(&tick);
            let d = self.arb.on_tick(tick.ts_ns, self.quiet_now(tick.ts_ns));
            self.arb_exec(d);
        }
        self.p6_last_scan_ns = rescan_at;
    }

    /// P2 latch 拍点（§7-P2）：≤ target 的最大网格点（网格锚 = 下一点
    /// `vb_next_ns`、间距 = 当前面板周期）。latch ≤ now = 迟到（即时呈现
    /// 的退化特例）；target 跨多档取最远不外推网格。
    fn latch_point(&self, target_ns: u64) -> u64 {
        let p = self.panel.period_ns();
        let mut t = self.vb_next_ns;
        while t > target_ns {
            t -= p; // 网格单调下探（target ≥ 0 恒可止）
        }
        while t + p <= target_ns {
            t += p; // 远期 target 对齐最近网格（不外推不越界）
        }
        t
    }

    /// P2 在途帧到点呈现（每轮回环顶，serve deadline min 臂保证最迟本拍
    /// 醒）：per_frame 形态先扫描（拍 = 扫描，ts 走 DET 虚拟钟）再投递；
    /// 周期形态呈现拍序 = 下一将拍点（与 vblank 同域，T6 一号到底）。
    /// C6/S10 暂缓帧每拍过表新鲜度门（`await_table`，裁决单源 lib `await_verdict`）：
    /// 表可能滞后 → 续等；表新鲜 → wid 在表按新快照的分类、原目标拍呈现，不在表
    /// → 快照就是真相、窗不存在，当场按 Hidden 空集呈现；帽到 → 同上两格的帽到形
    /// （拿手里的表呈现 / Hidden——wmd 不应答时的保险）。
    fn tick_latch(&mut self) {
        let (sid, awaiting, chk, grace, held_gate) = match self.pending.as_ref() {
            Some(p) => (p.surface_id, p.await_table, p.await_chk_ns, p.await_grace, p.held_gate),
            None => return,
        };
        if awaiting {
            let now = now_ns();
            if now < chk {
                return;
            }
            let cls = classify_surface(sid, &self.wm.entries, self.wm.count);
            let (until, latch_orig) = match self.pending.as_ref() {
                Some(p) => (p.await_until_ns, p.latch_ns),
                None => return,
            };
            // wm 面半路关闭则按兼容档（与 classify_now 的回退同律）。
            let wm_on = self.wm.state == WmPrivState::Active && self.wm.wmsub_latched;
            let verdict = await_verdict(table_lagging(self.wm.dirty, self.wm.get_inflight, grace > 0), now >= until, cls != SurfaceClass::Unknown);
            let resolved: Option<(SurfaceClass, &'static str)> = match verdict {
                AwaitVerdict::Hold => None, // 表可能滞后：续等
                AwaitVerdict::TakeTable => Some((cls, if held_gate { "gate" } else { "table" })),
                AwaitVerdict::TakeCap => Some((cls, "cap")),
                AwaitVerdict::GoneFresh => {
                    let fall = if wm_on { SurfaceClass::Hidden } else { SurfaceClass::AppCompat };
                    Some((fall, "fresh")) // 快照就是真相：窗不存在
                }
                AwaitVerdict::GoneCap => {
                    let fall = if wm_on { SurfaceClass::Hidden } else { SurfaceClass::AppCompat };
                    Some((fall, "cap")) // 帽到：wmd 不应答的保险
                }
            };
            match resolved {
                Some((c, why)) => {
                    if let Some(p) = self.pending.as_mut() {
                        p.await_table = false;
                        p.class = c;
                        // 快照确认 wid 不在表：不等原目标拍，当场空集呈现、让出在途槽；
                        // 表到了：按原目标拍（已过即现在）。
                        p.latch_ns = if matches!(why, "table" | "gate") { latch_orig.max(now) } else { now };
                        // gate 行走自己的帽（DIAG_GATE_LINES），不与 why=fresh 共用 diag_await。
                        let budget = if held_gate { &mut self.diag_gate } else { &mut self.diag_await };
                        if *budget > 0 {
                            *budget -= 1;
                            println!(
                                "guifbd: await-table wid={} ns={} why={} cls={:?}",
                                sid,
                                now.saturating_sub(until - AWAIT_TABLE_CAP_NS),
                                why,
                                c
                            );
                        }
                    }
                }
                None => {
                    if let Some(p) = self.pending.as_mut() {
                        // 只差入途宽限（事件在通道里、下一轮 wm 排水就排到）：
                        // 下一拍立即可判；dirty/inflight 在途则按步长复查。
                        p.await_chk_ns = if grace > 0 { now } else { now + AWAIT_TABLE_STEP_NS };
                    }
                    return;
                }
            }
        }
        let Some(latch) = self.pending.as_ref().map(|p| p.latch_ns) else { return };
        let now = now_ns();
        if now < latch {
            return;
        }
        self.latch_fire(now);
    }

    /// 在途帧 latch 拍（serve deadline 臂面——None = 无在途；暂缓帧以复查拍
    /// 为臂）。
    fn pending_ref(&self) -> Option<u64> {
        self.pending.as_ref().map(|p| if p.await_table { p.await_chk_ns } else { p.latch_ns })
    }

    /// 呈现时戳裁决（latch 呈现 / 即时呈现共尾）：per_frame = 扫描即拍
    ///（ts = DET 虚拟钟 / FREE 直通；丢帧旋钮吞 tick 时呈现仍发生——seq
    /// 已耗，ts 退化 now）；周期形态 = 呈现拍序 = 下一将拍点（与 vblank
    /// 同域，T6 一号到底）。
    fn present_stamp(&mut self, now: u64) -> (u64, u64) {
        if self.panel.per_frame() {
            self.p6_last_scan_ns = now;
            match self.panel.on_scan(now) {
                Some(tick) => {
                    self.deliver_tick(&tick);
                    let d = self.arb.on_tick(tick.ts_ns, self.quiet_now(tick.ts_ns));
                    self.arb_exec(d);
                    (tick.ts_ns, tick.seq)
                }
                None => (now, self.panel.seq_now()),
            }
        } else {
            (now, self.panel.next_seq())
        }
    }

    /// 在途帧呈现本体（P2 latch 拍与桌面揭幕末步共尾）：blit + 抽样 + 回执环
    /// + parked 应答（callback / release）+ A8 内容节拍窗。blit 读失败 =
    /// loud + 弃帧（不 trap——单客户端槽复用竞态是已知面，诚实丢弃好过杀服务）。
    fn latch_fire(&mut self, now: u64) {
        let Some(pf) = self.pending.take() else { return };
        self.present_frame(pf, now);
    }

    /// 一帧的原样呈现（`latch_fire` 的本体；揭幕末步也走这里——与现役提交
    /// 路径逐字节同、带缓存 seed 与 7 点抽样照跑）。
    fn present_frame(&mut self, pf: PendingFrame, now: u64) {
        let (scan_ns, seq) = self.present_stamp(now);
        // Diagnostic image only: delay real queued work, not the measured clock.
        #[cfg(feature = "frame-probe")]
        if self.probe_remaining > 0 && pf.feedback_target != 0 && !self.panel.per_frame() {
            self.probe_remaining -= 1;
            let until = pf.feedback_target.saturating_add(60_000_000);
            if now_ns() < until {
                let _ = berry_thread_sleep(until);
            }
        }
        // 带裁剪/vgpu 钩子/带缓存双写/带重放统一在 blit_and_sample 共尾
        //——surface 分类随行（P2 latch 呈现与 SUBMIT 即时面同口径）。
        let Some((presented_ns, all_pass, n_pass)) = guifbd::completion::after_blit(
            self.panel.per_frame(), scan_ns,
            || self.blit_and_sample(pf.vmo, pf.full, &pf.rects, pf.rect_count, pf.class, pf.surface_id),
            now_ns,
        ) else {
            // 读失败 = loud + 诚实弃帧（不 trap——单客户端槽复用竞态是已
            // 知面）：环记 DISCARDED、parked callback 答弃、parked release
            // 归还（别名留 held 由 release 面迁回），谱系不动。
            eprintln!("guifbd: latch blit fail drop token={}", pf.token);
            if pf.token != 0 {
                let rec = gp::FrameTimingRep {
                    frame_token: pf.token,
                    presented_ns: 0,
                    seq: 0,
                    refresh_ns: self.panel.period_ns() as u32,
                    flags: gp::FRAME_TIMING_F_DISCARDED
                        | if pf.full { gp::FRAME_TIMING_F_FULL } else { 0 },
                };
                self.tokens[pf.token as usize % TOKEN_RING] = rec;
                if self.cb_park.is_some() && self.cb_park_token == pf.token {
                    self.answer_cb_discarded();
                }
            }
            if self.rel_park.is_some() {
                self.answer_release();
            }
            return;
        };
        self.publish_frame(pf.feedback_target, presented_ns);
        if pf.token != 0 {
            self.present_seq = self.present_seq.wrapping_add(1);
            let rec = gp::FrameTimingRep {
                frame_token: pf.token,
                presented_ns,
                seq,
                refresh_ns: self.panel.period_ns() as u32,
                flags: gp::FRAME_TIMING_F_PRESENTED
                    | if pf.full { gp::FRAME_TIMING_F_FULL } else { 0 },
            };
            self.tokens[pf.token as usize % TOKEN_RING] = rec;
            // parked FRAME_CALLBACK 同 token 即应答（token 异 park = 留座
            // 待其自帧——单客户端时序上不可达，防御面）。
            if self.cb_park.is_some() && self.cb_park_token == pf.token {
                self.answer_cb(presented_ns);
            }
        } else if !self.p5c_seen {
            self.p5c_seen = true;
            println!("P5C ok latch={}", presented_ns);
        }
        self.gfxf_check(all_pass, n_pass);
        // A8 内容节拍窗（per_frame 形态 LFC 天然内含——不走裁决）。
        self.cc_track(presented_ns);
        // parked RELEASE_WAIT：在途已清——全量归还。
        if self.rel_park.is_some() {
            self.answer_release();
        }
    }

    fn watch_asleep(&self) -> bool {
        self.watch_level_stamp.is_some() && self.arb.power_mode() == gp::POWER_OFF
    }

    fn publish_level(&mut self, off: bool, now: u64) -> bool {
        if now <= self.watch_level_stamp.unwrap_or(0) { return false; }
        let level = berry_pwproto::frame::panel_report(off, now);
        // A supervised replacement may inherit queued frame reports. Only
        // during handoff, yield a bounded number of times to the receiver.
        let mut budget = if self.watch_level_stamp.is_none() { berry_pwproto::frame::MAX_DRAIN } else { 0 };
        loop {
            match berry_channel_send(self.frame_tx, level.as_ptr(), level.len(), core::ptr::null(), 0) {
                0 => break,
                BERRY_ERR_BUSY if budget > 0 => {
                    budget -= 1;
                    let _ = berry_sys::berry_thread_yield();
                }
                _ => return false,
            }
        }
        self.watch_level_stamp = Some(now);
        self.frame_feedback = Default::default();
        true
    }

    // Only successful, visible, budgeted periodic frames enter the aggregate.
    fn publish_frame(&mut self, target: u64, done: u64) {
        let tx = self.frame_tx;
        if tx == 0 || !self.feedback_visible || self.panel.per_frame() { return; }
        let period = self.panel.period_ns();
        self.frame_feedback.observe(target, period, done, |msg| {
            let sent = berry_channel_send(tx, msg.as_ptr(), msg.len(), core::ptr::null(), 0) == 0;
            #[cfg(feature = "frame-probe")]
            println!("BFR TX target={} period={} done={} misses={} sent={}",
                target, period, done, msg[4], sent as u8);
            sent
        });
    }

    /// 在途帧压弃（新 P2 到席 / UNSQUASHABLE 除外）：回执环记 DISCARDED、
    /// parked callback 同 token 即答 DISCARDED；别名留 held 归 RELEASE 面。
    fn squash_pending(&mut self) {
        let Some(old) = self.pending.take() else { return };
        if old.token != 0 {
            let rec = gp::FrameTimingRep {
                frame_token: old.token,
                presented_ns: 0,
                seq: 0,
                refresh_ns: self.panel.period_ns() as u32,
                flags: gp::FRAME_TIMING_F_DISCARDED
                    | if old.full { gp::FRAME_TIMING_F_FULL } else { 0 },
            };
            self.tokens[old.token as usize % TOKEN_RING] = rec;
            if self.cb_park.is_some() && self.cb_park_token == old.token {
                self.answer_cb_discarded();
            }
        }
        println!("guifbd: p2 squash token={}", old.token);
    }

    /// parked FRAME_CALLBACK 应答（呈现形）。
    fn answer_cb(&mut self, presented_ns: u64) {
        if let Some(ch) = self.cb_park.take() {
            let rep = gp::FrameDoneRep {
                status: gp::FRAME_PRESENTED,
                credits: (CREDITS - self.held_n) as u8,
                present_seq: self.present_seq,
                presented_ns,
            };
            let mut out = [0u8; 16];
            let n = gp::encode_frame_done_rep(&mut out, &rep);
            send_rep(ch, &out[..n]);
        }
    }

    /// parked FRAME_CALLBACK 应答（压弃形——FRAME_DISCARDED）。
    fn answer_cb_discarded(&mut self) {
        if let Some(ch) = self.cb_park.take() {
            let rep = gp::FrameDoneRep {
                status: gp::FRAME_DISCARDED,
                credits: (CREDITS - self.held_n) as u8,
                present_seq: self.present_seq,
                presented_ns: 0,
            };
            let mut out = [0u8; 16];
            let n = gp::encode_frame_done_rep(&mut out, &rep);
            send_rep(ch, &out[..n]);
        }
    }

    /// parked RELEASE_WAIT 应答（在途已清——全量归还；与即时面同码共尾）。
    fn answer_release(&mut self) {
        if let Some(ch) = self.rel_park.take() {
            let k = self.held_n;
            let mut ids = [0u32; gp::RELEASE_MAX];
            let mut hs_out = [0u32; gp::RELEASE_MAX];
            for i in 0..k {
                ids[i] = self.held[i].0;
                hs_out[i] = self.held[i].1;
            }
            self.held_n = 0;
            let mut out = [0u8; 4 + 4 * gp::RELEASE_MAX];
            match gp::encode_release_rep(&mut out, &ids[..k]) {
                Some(n) => send_rep_handles(ch, &out[..n], &hs_out[..k]),
                None => trap(), // k ≤ 2 恒 ≤ 帽；防御面
            }
        }
    }

    /// A8 内容节拍窗（呈现面量稳态内容 hz——窗口 500ms 最少 3 帧成窗）：
    /// 窗满折 hz 入仲裁（on_content_cadence；per_frame 形态天然内含不走
    /// 裁决）+ k 变更/lfc-off 证据行（读即清）。
    fn cc_track(&mut self, presented_ns: u64) {
        if self.cc_start_ns == 0 {
            self.cc_start_ns = presented_ns;
            self.cc_n = 0;
        }
        self.cc_n += 1;
        let span = presented_ns.saturating_sub(self.cc_start_ns);
        if span < CC_WINDOW_NS || self.cc_n < CC_MIN_N {
            return;
        }
        // 帧距均值折 hz（n 帧间隔数 = n-1；u64 域防溢）。
        let hz = ((self.cc_n as u64 - 1) * 1_000_000_000 / span) as u16;
        if !self.panel.per_frame() {
            let d = self.arb.on_content_cadence(hz);
            self.arb_exec(d);
            if self.arb.take_warn_lfc_off() {
                println!("PANELARB lfc-off");
            }
            let k = self.arb.lfc_k();
            if k != self.cc_last_k {
                self.cc_last_k = k;
                println!("PANELARB lfc k={}", k);
            }
        }
        // 窗滚动（新窗自本帧起）。
        self.cc_start_ns = presented_ns;
        self.cc_n = 1;
    }

    /// parked wait 入座（VBLANK_WAIT / OP_VBLANK_TIMING 共用单车位）：
    /// 随行 handle 拒面、已停 ST_BUSY（A3-d③）、无即刻应答——tick_vsync
    /// 到点按 `timing` 分 16B/24B 应答（deadline min 臂保证最迟一个空闲
    /// 帽内到点）。
    fn park_vblank(&mut self, ch: Handle, hs: &[Handle], timing: bool) {
        if !hs.is_empty() {
            close_all(hs);
            st_rep(ch, gp::ST_BAD);
            return;
        }
        if self.vb_parked || self.watch_asleep() {
            st_rep(ch, gp::ST_BUSY);
            return;
        }
        // 刀3 A7：等拍即活动——停帧破除（Resume 证据）先于入座排点。
        let d = self.arb.on_activity(now_ns());
        self.arb_exec(d);
        self.vb_parked = true;
        self.vb_park_ch = ch;
        self.vb_park_timing = timing;
        // P6 首听众锚（boot 后无内容零扫描——latch 未发生过）：锚 now 使
        // 自刷新重扫窗（max_interval）起算，parked 应答 ≤ 1s 保底。
        if self.panel.per_frame() && self.p6_last_scan_ns == 0 {
            self.p6_last_scan_ns = now_ns();
        }
        self.vsync_schedule();
    }

    /// A7 静默判定（armed/parked/boost 窗/在途帧四汇拢；SUBMIT/pulse 的
    /// 活动破除走 on_activity 直达面，不入此布尔——P2 在途呈现 = 活动面）。
    fn quiet_now(&self, now: u64) -> bool {
        !self.vb_armed && !self.vb_parked && !self.arb.boost_active(now) && self.pending.is_none()
    }

    /// 决策执行面（刀3 A9）：Switch → 软面板切档受理（拒 → 回滚重裁）+
    /// 排点驱动在飞 2 帧窗；StopFrame/Resume → A7 证据行（调度语义即零
    /// 唤醒基线：撤点 = 不排点；Resume 不自排点——活动源（armed/park 排
    /// 点 / pulse 的 Switch 排点）各持排点权；撤回在途切档的那一支受理了也不
    /// 排点，它没有在飞窗）。证据行无 ` ok` 形态（smoke
    /// 标记互撞纪律）。
    fn arb_exec(&mut self, d: gp::arbiter::Decision) {
        if self.arb.take_warn_no_g() {
            println!("PANELARB nog");
        }
        match d {
            gp::arbiter::Decision::Stay => {}
            gp::arbiter::Decision::Switch { hz, src } => {
                if src == gp::arbiter::Src::TierCap {
                    let old = self.panel.hz();
                    let now = now_ns();
                    if self.panel.force_refresh(hz, now).is_none() {
                        eprintln!("guifbd: panelarb cap switch rejected hz={hz}");
                        self.arb.on_switch_rejected(old);
                    } else if old != hz {
                        if !self.panel.per_frame()
                            && (self.vb_scheduled
                                || self.vb_armed
                                || self.vb_parked
                                || self.pending.is_some())
                        {
                            // The old schedule may be an earlier high-rate
                            // point; re-arm from now so no frame is submitted
                            // above the newly projected cap.
                            self.vb_next_ns = now.saturating_add(self.panel.period_ns());
                            self.vb_scheduled = true;
                        }
                        if hz < old {
                            // A frame queued against the old high-rate grid
                            // must not slip through before one new-cap period
                            // has elapsed.  This is the one-frame pressure
                            // boundary: keep a far-future target, but move an
                            // imminent latch to the first legal cap point.
                            if let Some(pending) = self.pending.as_mut() {
                                pending.latch_ns = pending
                                    .latch_ns
                                    .max(now.saturating_add(self.panel.period_ns()));
                            }
                        }
                        // The required `eco:` line is emitted by the
                        // generation refresh; keep normal switch evidence for
                        // cadence correlation.
                        println!("PANELARB sw hz={} src={}", hz, arb_src_label(src));
                    }
                    return;
                }
                // 请求与面板现行档相同又被受理：那是软面板撤回在途的那次切档，面板不动。
                let cancel = self.panel.hz() == hz;
                if self.panel.request_refresh(hz).is_none() {
                    // 被拒不打 `sw` 行。裁决档对到面板的去向——在途的那一档，没有在途才是
                    // 现行档（on_switch_rejected）：对到现行档的话，等在途的那次切档落地两者
                    // 就对不上，这期间的输入脉冲是空操作。留一行证据：脉冲落在切档在途窗里
                    // 又没起臂时，串口上只看得到「发了脉冲、没有切换行」。
                    match self.panel.pending_hz() {
                        Some(pending) => println!(
                            "PANELARB rej hz={hz} cur={} inflight={pending} src={}",
                            self.panel.hz(),
                            arb_src_label(src)
                        ),
                        None => println!("PANELARB rej hz={hz} cur={} src={}", self.panel.hz(), arb_src_label(src)),
                    }
                    self.arb.on_switch_rejected(self.panel.pending_hz().unwrap_or(self.panel.hz()));
                } else if cancel {
                    println!("PANELARB keep hz={} src={}", hz, arb_src_label(src));
                } else {
                    self.vsync_schedule(); // 在飞 2 帧窗须拍驱动（armed/parked 可双空）
                    println!("PANELARB sw hz={} src={}", hz, arb_src_label(src));
                }
            }
            gp::arbiter::Decision::StopFrame => self.arb_line("PANELARB stop"),
            gp::arbiter::Decision::Resume => self.arb_line("PANELARB resume"),
        }
    }

    /// `PANELARB stop`/`resume` 证据行（有帽：余额为零即静默——裁决照常执行，只是不再打行）。
    fn arb_line(&mut self, s: &str) {
        if self.diag_arb > 0 {
            self.diag_arb -= 1;
            println!("{}", s);
        }
    }

    /// `guifbd: wid gone` 行（有帽）：窗已摘或已隐藏的在途帧，表到手那一拍当场按空集呈现（`src=latch`）。
    /// 入途拍就不在新鲜表里的提交走 C6 的 `await-table … why=fresh cls=Hidden` 行，不另打。
    fn gone_line(&mut self, wid: u32, src: &str) {
        if self.diag_gone > 0 {
            self.diag_gone -= 1;
            println!("guifbd: wid gone wid={} src={} cls=Hidden", wid, src);
        }
    }

    /// serve 时钟醒检查（回环顶）：仲裁 next_wake 到点 → on_time 无拍评
    /// 估（降档驻留 / boost 到期推进——停帧态恒 None 零醒）。
    fn arb_on_time(&mut self) {
        let now = now_ns();
        if let Some(w) = self.arb.next_wake(now) {
            if now >= w {
                let d = self.arb.on_time(now, self.quiet_now(now));
                self.arb_exec(d);
            }
        }
    }

    /// Re-read the projected TierReceipt once per existing serve-loop budget.
    /// The generation gate makes duplicate reads cheap, while a new pressure
    /// generation updates the arbiter before this loop's frame tick.  No extra
    /// channel, waiter, or polling loop is introduced.
    fn refresh_tier_projection(&mut self) {
        let Some(raw) = read_tier_projection(self_proc_h()) else { return };
        let Some(next) = self.tier.accept_newer_for_gfx(raw) else { return };
        let now = now_ns();
        let Some(update) = self.arb.apply_tier_projection(
            next.receipt.gen,
            next.max_refresh_hz,
            next.target_fps_cap,
            now,
        ) else {
            return;
        };
        if update.cap_hz != 0 && update.source_hz > update.cap_hz {
            println!("eco: panelarb cap={} src={}", update.cap_hz, update.source_hz);
        }
        self.tier = next;
        self.arb_exec(update.decision);
    }

    /// present 域轮询（一路至多一条：严格串行 RPC；返回是否处理过消息）。
    /// **每轮 poll 前重置 nb/nh 容量**（A1-b——recv 出参 in-out，漏重置 =
    /// 容量 0 恒 -EINVAL 死循环）；出参 8 槽（SUBMIT 随行 VMO 别名迁入）。
    /// S10 门闭窗（模块头注）：收到 SUBMIT 之后、处理之前再排一遍 wm 事件通道（非阻塞，只在
    /// Active 态）——服务环顶那次排水与本条消息之间若被抢占，Table 通知可能恰好落在排水的
    /// EAGAIN 之后、启动器的整帧已经进了 present 通道；不多排这一次，`submit` 入途拍看到
    /// dirty/inflight 都是 0，整帧按旧表裁。排到了东西就当场 `wm_pull`（拉表请求先于 token
    /// 应答发出——不变量，见模块头 S10 注；不先发，答完 token 到回环顶之间被抢占时，客户端紧随
    /// token 的 FRAME_CALLBACK 经 wmd 中继先到并占住它，TABLE_GET 排不进 wmd，扣住的帧互等到帽），
    /// 再走一拍 `tick_latch`（PR-2 的空集帧先按原序呈现），然后处理手里的 SUBMIT。只多一次
    /// recv 与一次非阻塞 send，不阻塞、不等。
    fn poll_present(&mut self, ch: Handle) -> bool {
        let mut msg = [0u8; 256];
        let mut hout = [0u32; 8];
        let mut nb = msg.len();
        let mut nh = hout.len();
        let s = berry_channel_recv(
            ch,
            msg.as_mut_ptr(),
            &mut nb,
            hout.as_mut_ptr(),
            &mut nh,
        );
        if s == BERRY_ERR_AGAIN {
            return false;
        }
        if s != 0 {
            trap(); // 非 -EAGAIN 错码 = 通道链断（boot 定值接线，真死亡面）
        }
        if nb != 0 && msg[0] == gp::OP_SUBMIT && self.wm.state == WmPrivState::Active && self.wm_drain() {
            self.wm_pull(); // 排到通知先把拉表发出去：TABLE_GET 先于 token 应答进 wmd 队列（模块头 S10 注）
            self.tick_latch();
        }
        self.handle_present(ch, &msg[..nb], &hout[..nh]);
        true
    }

    /// hdi 域轮询（同上；出参 8 槽——REG_VBLANK event / PREPARE VMO 迁入）。
    fn poll_hdi(&mut self, ch: Handle) -> bool {
        let mut msg = [0u8; 256];
        let mut hout = [0u32; 8];
        let mut nb = msg.len();
        let mut nh = hout.len();
        let s = berry_channel_recv(
            ch,
            msg.as_mut_ptr(),
            &mut nb,
            hout.as_mut_ptr(),
            &mut nh,
        );
        if s == BERRY_ERR_AGAIN {
            return false;
        }
        if s != 0 {
            trap();
        }
        self.handle_hdi(ch, &msg[..nb], &hout[..nh]);
        true
    }

    /// console 路轮询（段② 语义 + FULL 记账升格）。出参恒 null：svcmgr
    /// 转发端零随行 face（若有 handle 进来 = 容量不足保原样挂队，不丢——
    /// recv 语义，非静默丢弃面）。
    fn poll_console(&mut self, ch: Handle) -> bool {
        let mut msg = [0u8; 256];
        let mut nb = msg.len();
        let mut nh = 0usize;
        let s = berry_channel_recv(ch, msg.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh);
        if s == BERRY_ERR_AGAIN {
            return false;
        }
        if s != 0 {
            trap();
        }
        if !self.served {
            self.served = true;
            // 首条消息标记（状态谓词非竞速：矩阵打印持续不断 → 首条必达；
            // 标记本身经 stdout 回 console → 串口 + 回扇 fb = 自证闭环单
            // 发，无风暴——put_str 上屏不再回发）。
            println!("FBSERVE ok");
        }
        // 消息边界可能落在 UTF-8 码点内部，解码状态随服务保留。
        if !self.gui {
            self.console_text.write(&mut self.con, &msg[..nb], CON_FG, CON_BG);
            // B1-b：vgpu 帧提交钩子（v2 全帧异步——console 路 Fbcon 零脏区
            // 上报保持全帧形；ramfb 相 None 恒短路零开销）。
            if let Some(v) = self.vgpu.as_mut() {
                v.submit_full();
            }
        }
        // FULL 纯记账：每条消息语义 = 一次 submit(FULL) 走同一呈现谱系
        // （「无 damage 不提交」day-one 执法面）——console 不占 credits、
        // 不发 token、不入 held（R2 A2-a：同步直写与记账并行不悖）。
        self.console_full_n += 1;
        self.present_seq = self.present_seq.wrapping_add(1);
        true
    }

    /// wm 私有通道轮询（serve 首路，排 present 之前；**死锁红线**：SUBMIT/COMMIT 处理
    /// 路径内零 wm 通道 send/recv/wait——本臂与下属全部 wm 面只在 serve
    /// 循环）。AwaitHandle = 'm' 交接接收 + 帽检查；Active = drain 通知/
    /// 应答 + dirty 拉表；Disabled 无臂。返回本拍是否处理过（处理过 =
    /// 回环顶重询，poll-first 无丢唤醒）。
    fn poll_wm(&mut self) -> bool {
        let acted = match self.wm.state {
            WmPrivState::AwaitHandle => self.wm_await(),
            WmPrivState::Active => self.wm_drain(),
            WmPrivState::Disabled => false,
        };
        self.wm_pull(); // Active 拉表臂（内部三重门自守；新转入同拍首拉）
        // C6：本轮 wm 排水走完——通道里原有的事件都已排到（dirty/inflight
        // 位接手表达「表仍在途」），暂缓帧的入途宽限到此为止。
        if let Some(p) = self.pending.as_mut() {
            p.await_grace = 0;
        }
        acted
    }

    /// wm 'm' 交接接收（AwaitHandle 态——poll_wm 臂内）：非阻塞
    /// `berry_channel_recv(stdin_h(), …双出参)`（read(0) 桩无 handle 出参
    /// 窗，交接字节 'w'/'n' 已被 boot 首读吃掉——'m' 是交接通道内第二条
    /// 消息恰序在后）。收到 'm'+恰 1 handle（svcmgr wmsub 代发合同）→
    /// evt 落值 + close stdin + 转 Active + dirty 即刻首拉；10s 帽到/畸形
    /// → close stdin + Disabled loud 一次。
    fn wm_await(&mut self) -> bool {
        if now_ns() >= self.wm.await_deadline_ns {
            self.wm_disable("await cap");
            return true;
        }
        let hstdin = stdin_h();
        if hstdin == 0 {
            // 老 spawn 面（env 块无 stdin 通道端——handle 0 恒非法值）：
            // 'm' 不可达，本臂零 recv（-EBADF trap 面）；10s 帽到自落
            // Disabled（版本混布防御：Ramfb + fallback 带照跑）。
            return false;
        }
        let mut msg = [0u8; 256];
        let mut hout = [0u32; 8];
        let mut nb = msg.len();
        let mut nh = hout.len();
        let s = berry_channel_recv(
            hstdin,
            msg.as_mut_ptr(),
            &mut nb,
            hout.as_mut_ptr(),
            &mut nh,
        );
        if s == BERRY_ERR_AGAIN {
            return false;
        }
        if s != 0 {
            trap(); // 非 -EAGAIN 错码 = 交接通道链断（boot 定值接线，真死亡面）
        }
        // Optional send-only feedback endpoint; never extend the WM deadline.
        if nb == 1 && matches!(msg[0], b'f' | b'F') {
            if nh == 1 && self.frame_tx == 0 {
                self.frame_tx = hout[0];
                // Re-publish the current state on a supervised display restart.
                if msg[0] == b'F' && !self.publish_level(self.arb.power_mode() == gp::POWER_OFF, now_ns()) {
                    trap();
                }
                #[cfg(feature = "frame-probe")]
                println!("BFR link ready");
            } else {
                close_all(&hout[..nh]);
            }
            return true;
        }
        if nb == 1 && msg[0] == b'm' && nh == 1 {
            // 随行 handle 持全四权（内核 channel_create 两端恒授、权随消息
            // 令牌迁移）——直接可收发，无需先 dup。
            self.wm.evt = hout[0];
            self.wm.state = WmPrivState::Active;
            self.wm.dirty = true;
            let _ = berry_handle_close(stdin_h()); // 交接通道使命毕（无第二读者面）
            return true;
        }
        // 畸形（非 'm' tag / 零/多 handle——svcmgr 合同下双重不可达角）：
        // 随行 handle 收口丢弃 + Disabled。
        close_all(&hout[..nh]);
        self.wm_disable("handoff bad");
        true
    }

    /// wm 事件通道 drain（Active 态——通知+应答同通道同 FIFO）。帧判别先
    /// `parse_wm_evt` 后 `parse_wm_snapshot_rep`（执法域不相交：事件帧首
    /// 字节 0x90..=0x92、快照应答首字节 ST_OK=0，两解析器互斥拒对方帧）。
    /// Table(v) ≠ version → dirty（同版本 = 已是真值，幂等无操作）；
    /// Back/BackAck 防御忽略（guifbd 非返回键消费面）；快照 Ok → 全量真值
    /// 落值（迟到应答接——幂等无害）+ band_replan + `WMSUB ok` latch 恰
    /// 一次；Err/None → loud 一次不重拉（下拍 Table 通知再臂自愈）。返回
    /// 是否处理过帧。
    fn wm_drain(&mut self) -> bool {
        let evt = self.wm.evt;
        let mut acted = false;
        loop {
            let mut msg = [0u8; 256];
            let mut hout = [0u32; 8];
            let mut nb = msg.len();
            let mut nh = hout.len();
            let s = berry_channel_recv(evt, msg.as_mut_ptr(), &mut nb, hout.as_mut_ptr(), &mut nh);
            if s == BERRY_ERR_AGAIN {
                break;
            }
            if s != 0 {
                trap(); // 非 -EAGAIN 错码 = evt 通道链断（boot 定值接线）
            }
            if nh > 0 {
                // 本通道合同零随行 handle（wmd 只发 5B 事件/快照帧）——防御
                // 收口（拒收面 close 随行纪律）。
                close_all(&hout[..nh]);
            }
            acted = true;
            match gp::parse_wm_evt(&msg[..nb]) {
                Some(gp::WmEvt::Table(v)) => {
                    if v != self.wm.version {
                        self.wm.dirty = true;
                    }
                }
                Some(gp::WmEvt::Configure(v)) => {
                    let evt = gp::WmEvt::Configure(v);
                    let _ = guifbd::apply_wm_metrics(&mut self.wm.metrics, &evt, true);
                }
                Some(gp::WmEvt::DisplayMetrics(v)) => {
                    let evt = gp::WmEvt::DisplayMetrics(v);
                    let _ = guifbd::apply_wm_metrics(&mut self.wm.metrics, &evt, true);
                }
                Some(_) => {} // Back/BackAck/Vis/Style 防御忽略
                None => match gp::parse_wm_snapshot_rep(&msg[..nb]) {
                    Some(Ok(snap)) => {
                        self.wm.entries = snap.entries;
                        self.wm.count = snap.count;
                        self.wm.version = snap.version;
                        self.wm.get_inflight = false;
                        self.band_replan();
                        self.e2e_sync_fg();
                        // C6：表已新鲜——暂缓中的帧下一拍立刻重分类（不等复查步长）。
                        // PR-2（第二轮后半）：在途的带窗帧若自窗在这张新表里已摘或已隐藏，不等原目标拍——
                        // 当场按 Hidden 空集呈现、让出在途槽、回执照答 PRESENTED（客户端的事务
                        // SUBMIT..RELEASE 早一步收口，别人的帧不必等它到拍；客户端的泵只认 PRESENTED，
                        // 拒答或 DISCARDED 都会让它走 fail）。呈现拍的 plan_targets 本来也会把它裁成空集
                        // （契约 C6），这里只是把那一拍提前到表到手。
                        // 触发条件：帧的目标拍在入途拍之后（target_present_ns > 入途拍 lattice，`latch_now=0`）
                        // 且销窗落在入途期内。现行生产形里应用窗只有建窗后的首帧是在途帧，相机等连续出帧
                        // 应用的每一帧都即时呈现（latch_now=1），关窗那一刻没有在途帧——这一支在生产形
                        // 不可达（生产形多靴关窗零行），只在「目标拍推到未来」的工装上打到过；逻辑
                        // 与 C6 的 why=fresh 同一尾（Hidden 空集、PRESENTED）。
                        let now = now_ns();
                        let mut gone: Option<u32> = None;
                        if let Some(p) = self.pending.as_mut() {
                            if p.await_table {
                                p.await_chk_ns = 0;
                            } else if p.token != 0
                                && matches!(p.class, SurfaceClass::WinApp | SurfaceClass::WinBand)
                                && !matches!(
                                    classify_surface(p.surface_id, &self.wm.entries, self.wm.count),
                                    SurfaceClass::WinApp | SurfaceClass::WinBand
                                )
                            {
                                p.class = SurfaceClass::Hidden;
                                p.latch_ns = now;
                                gone = Some(p.surface_id);
                            }
                        }
                        if let Some(w) = gone {
                            self.gone_line(w, "latch");
                        }
                        if !self.wm.wmsub_latched {
                            self.wm.wmsub_latched = true;
                            println!("WMSUB ok");
                        }
                        // 表更新可观测行（有帽）：版本、表项数、前台真值（C3：可见 ∧
                        // APP 层 ∧ 不带桌面旗标 ∧ 几何非空；老 wmd 没有桌面旗标、又认不出
                        // 桌面而表里还有可见 APP 窗时印 `fg=?`——真值未知，消费者不得当
                        // 成 0）、桌面自窗 id、带集每槽矩形，再逐项一行（id/层/旗/z/有效
                        // 几何）——别车道（apps/shell/svc）对拍「窗表里怎么认桌面自窗、
                        // 怎么认有应用在前台」就看这些行。
                        let flagged = guifbd::desktop_flag_present(&self.wm.entries, self.wm.count);
                        let desk = guifbd::desktop_self(&self.wm.entries, self.wm.count, self.w as u32);
                        // 旗标路（现役）没有失效面，两条 loud 都不响；下面只在回退路（老 wmd 没有旗标）上响。
                        if !flagged {
                            match desk {
                                (Some(si), None) => {
                                    // 回退路的失效面：认到状态栏、它之后已有别的表项、而紧随的不是 APP 层（别的进程
                                    // 的建窗插进了两条之间）——此后桌面自窗按普通 APP 窗进 SysFace 遮挡集、桌面画不
                                    // 出来——loud 一次。表里只有状态栏一条（启动器建两条窗之间那一拍的正常过渡）不算。
                                    if self.wm.count.min(self.wm.entries.len()) >= si + 2 && !self.desk_loud {
                                        self.desk_loud = true;
                                        eprintln!(
                                            "guifbd: desk self unrecognized sb={:?} desk={:?} n={} (desktop will not paint)",
                                            desk.0.map(|i| self.wm.entries[i].id),
                                            desk.1.map(|i| self.wm.entries[i].id),
                                            self.wm.count
                                        );
                                    }
                                }
                                (Some(_), _) => {
                                    // 回退路在用（老 wmd 没有桌面旗标，桌面自窗靠几何启发式认出了自窗对）——loud 一次。
                                    if !self.desk_heur_loud {
                                        self.desk_heur_loud = true;
                                        eprintln!(
                                            "guifbd: desktop flag absent, desktop self by heuristic sb={:?} desk={:?} n={}",
                                            desk.0.map(|i| self.wm.entries[i].id),
                                            desk.1.map(|i| self.wm.entries[i].id),
                                            self.wm.count
                                        );
                                    }
                                }
                                _ => {}
                            }
                        }
                        if self.diag_tbl > 0 {
                            self.diag_tbl -= 1;
                            let fg = fg_app_count(&self.wm.entries, self.wm.count, desk.1);
                            use core::fmt::Write as _;
                            let mut fg_buf = [0u8; 12];
                            let fg_len = {
                                let mut fg_w = ByteBuf { buf: &mut fg_buf, n: 0 };
                                match fg {
                                    Some(n) => {
                                        let _ = write!(fg_w, "{}", n);
                                    }
                                    None => {
                                        let _ = write!(fg_w, "?");
                                    }
                                }
                                fg_w.n
                            };
                            let fg_txt = core::str::from_utf8(&fg_buf[..fg_len]).unwrap_or("?");
                            let mut bands_buf = [0u8; BAND_SLOTS * 24];
                            let mut bands_n = 0usize;
                            for (i, b) in self.bands.iter().enumerate() {
                                let Some(b) = b else { continue };
                                let t = if b.fallback { "F" } else { "W" };
                                bands_n += write_rect(&mut bands_buf[bands_n..], i, t, &b.rect);
                            }
                            let bands_txt = core::str::from_utf8(&bands_buf[..bands_n]).unwrap_or("");
                            println!(
                                "guifbd: tbl v={:x} n={} fg={} desk={} sb={} bands=[{}]",
                                self.wm.version,
                                self.wm.count,
                                fg_txt,
                                desk.1.map(|i| self.wm.entries[i].id as u32).unwrap_or(0),
                                desk.0.map(|i| self.wm.entries[i].id as u32).unwrap_or(0),
                                bands_txt
                            );
                            for e in self.wm.entries.iter().take(self.wm.count) {
                                println!(
                                    "guifbd: tbl e id={} L={} f={:02b} z={} xywh={},{}+{}+{}",
                                    e.id, e.layer, e.flags, e.z, e.x, e.y, e.w, e.h
                                );
                            }
                        }
                    }
                    _ => {
                        // Err（1B 错误应答——本通道不可能形）/ None（畸形）：
                        // inflight 清位 + loud 一次 + 不重拉。
                        self.wm.get_inflight = false;
                        if !self.wm.bad_rep_loud {
                            self.wm.bad_rep_loud = true;
                            eprintln!("guifbd: wm rep bad");
                        }
                    }
                },
            }
        }
        acted
    }

    /// wm 拉表臂（Active 态）：dirty ∧ !inflight → TABLE_GET 发 evt 通道。
    /// BUSY → 留拍重试（poll-first 自愈，不等 WRITABLE——通知+应答同队列，
    /// wmd serve 循环每轮 sweep drain 本通道即腾位）；他错码 = 防御 Disabled
    /// 降级（v1 通道无对端死面，理论不可达）。
    fn wm_pull(&mut self) {
        if self.wm.state != WmPrivState::Active || !self.wm.dirty || self.wm.get_inflight {
            return;
        }
        let mut req = [0u8; 4];
        let n = gp::encode_wm_table_get_req(&mut req);
        let s = berry_channel_send(self.wm.evt, req.as_ptr(), n, core::ptr::null(), 0);
        if s == 0 {
            self.wm.dirty = false;
            self.wm.get_inflight = true;
        } else if s != BERRY_ERR_BUSY {
            self.wm_disable("send bad");
        }
        // EBUSY：留拍重试（dirty 保持，下轮 poll_wm 再臂）
    }

    /// wm 面终态降级（Disabled loud 一次，幂等）：AwaitHandle 相 close
    /// stdin、Active 相 close evt。快照冻结在最后真值（从未接入 = 恒空）
    /// ——classify/带集回退该真值（fallback 底带起步形态）。
    fn wm_disable(&mut self, why: &str) {
        if self.wm.state == WmPrivState::Disabled {
            return;
        }
        match self.wm.state {
            WmPrivState::AwaitHandle => {
                let _ = berry_handle_close(stdin_h());
            }
            WmPrivState::Active => {
                let _ = berry_handle_close(self.wm.evt);
                self.wm.evt = 0;
            }
            WmPrivState::Disabled => {}
        }
        self.wm.state = WmPrivState::Disabled;
        self.wm.dirty = false;
        self.wm.get_inflight = false;
        eprintln!("guifbd: wm face off ({})", why);
    }

    /// 带集重算（双调用点：Srv::new boot 拍 fallback 底带起步 + wm 快照
    /// 接入拍〔wm_drain〕随真值重算；lib `plan_bands` 纯函数；warn 任一
    /// 真 = 超带高/带数帽 loud 一次）。快照重排带槽后旧缓存内容不失效
    /// ——下次 SysFace/WinBand 提交 A 位恒写覆盖自愈（窗口期 WinApp 重放
    /// 可能读到旧窗带像素，v1 接受）。
    fn band_replan(&mut self) {
        let (_, band_bot) = band_geometry(self.w, self.h);
        let (bands, warn, _total) = plan_bands(
            &self.wm.entries,
            self.wm.count,
            self.w as u32,
            self.h as u32,
            band_bot as u32,
        );
        if warn.iter().any(|&w| w) && !self.band_warn_loud {
            self.band_warn_loud = true;
            eprintln!("guifbd: band plan warn (over cap)");
        }
        // 带窗高过缓存行帽（按帧宽分档，宽幅才有）：那一槽不进缓存、不重放——裁剪与叠序照旧
        // （遮挡集是第一道防线），loud 一次。
        if self.band_cache.is_some()
            && !self.band_rows_loud
            && bands.iter().flatten().any(|b| b.rect.h as usize > self.band_rows)
        {
            self.band_rows_loud = true;
            eprintln!("guifbd: band rows over cache cap {} (slot uncached)", self.band_rows);
        }
        // 带区两层合成重排（不新分配，只在既有 band_cache 尾段划）：带集变化时清全部槽的
        // 覆盖位图与 under_ok，并清零 mask 位置变了的 two_layer 槽的 mask 字节（防旧布局
        // 残留字节被误当成覆盖率叠上屏）。带集没变时不碰 mask（保留启动器已存系统墨）。
        let changed = bands != self.bands;
        let carve = plan_band_carve(&bands, self.band_rows, self.w);
        let mut ink_bits = [0u8; BAND_SLOTS];
        for (slot, b) in bands.iter().enumerate() {
            if let Some(b) = b {
                ink_bits[slot] =
                    band_ink_bit(b, &self.wm.entries, self.wm.count, self.w as u32, self.h as u32);
            }
        }
        if changed {
            self.under_cov = [[0; UNDER_COV_WORDS]; BAND_SLOTS];
            self.under_ok = [false; BAND_SLOTS];
            if let Some(cache) = self.band_cache.as_deref_mut() {
                let bytes_len = cache.len() * 4;
                // SAFETY: cache 为独占可变切片，按字节清零不越界（plan_band_carve 保证）。
                let raw = unsafe {
                    core::slice::from_raw_parts_mut(cache.as_mut_ptr() as *mut u8, bytes_len)
                };
                for slot in 0..BAND_SLOTS {
                    if let Some(c) = carve[slot] {
                        if c.two_layer && carve[slot] != self.carve[slot] {
                            let mlen = c.rows * self.w;
                            if c.mask_off + mlen <= raw.len() {
                                raw[c.mask_off..c.mask_off + mlen].fill(0);
                            }
                        }
                    }
                }
            }
        }
        // 接过真实窗表快照（version != 0）后，SYSTEM 层在行帽内的带槽若仍划不下，loud 一次。
        if self.band_cache.is_some() && self.wm.version != 0 {
            for slot in 0..BAND_SLOTS {
                let (Some(b), Some(c)) = (bands[slot], carve[slot]) else { continue };
                if b.layer == gp::WM_LAYER_SYSTEM
                    && b.rect.h as usize <= self.band_rows
                    && !c.two_layer
                    && self.e2e_carve_loud & (1u8 << slot) == 0
                {
                    self.e2e_carve_loud |= 1u8 << slot;
                    eprintln!("guifbd: e2e carve short slot={}", slot);
                }
            }
        }
        self.bands = bands;
        self.carve = carve;
        self.band_ink_bits = ink_bits;
    }

    /// 两层合成前台同步（`wm_drain` 里 `band_replan` 之后）：
    /// - 前台铺到边窗 id 变了（含进/出铺到边态）→ 清全部槽覆盖位图与 `under_ok`；
    /// - 前台铺到边窗没变、墨色位变了 → 立刻用新墨色把墨色位翻转且 `under_ok` 的槽
    ///   全带行重合成一遍并把带矩形交 vgpu 上传（换主题时墨色即时翻、不等启动器出帧）。
    /// `band_cache == None` 时整段短路。
    fn e2e_sync_fg(&mut self) {
        if self.band_cache.is_none() {
            self.fg_e2e = None;
            return;
        }
        let next = fg_edge_to_edge_ink(&self.wm.entries, self.wm.count)
            .map(|(id, ink)| (id as u32, ink));
        let prev = self.fg_e2e;
        self.fg_e2e = next;
        match (prev, next) {
            (Some((p_id, p_ink)), Some((n_id, n_ink))) if p_id == n_id => {
                if p_ink != n_ink {
                    let mut dirty = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; BAND_SLOTS];
                    let mut dn = 0usize;
                    for slot in 0..BAND_SLOTS {
                        let bit = self.band_ink_bits[slot];
                        if (p_ink ^ n_ink) & bit == 0 || !self.under_ok[slot] {
                            continue;
                        }
                        let (Some(b), Some(c)) = (self.bands[slot], self.carve[slot]) else {
                            continue;
                        };
                        if !c.two_layer {
                            continue;
                        }
                        let ink_px = pack_ink_px(ink_rgb_for(n_ink & bit != 0), self.fmt);
                        self.compose_band_rect(slot, b.rect, ink_px);
                        dirty[dn] = b.rect;
                        dn += 1;
                    }
                    if dn > 0 {
                        let _ = self.vgpu_upload(&dirty[..dn]);
                    }
                }
            }
            _ => {
                if prev != next {
                    self.under_cov = [[0; UNDER_COV_WORDS]; BAND_SLOTS];
                    self.under_ok = [false; BAND_SLOTS];
                }
            }
        }
    }

    /// 按当前前台铺到边窗的墨色位与本槽归属位打包 `ink_px`（字节 3 恒 0）。
    fn slot_ink_px(&self, slot: usize) -> u32 {
        let ink = self.fg_e2e.map_or(0, |(_, i)| i);
        let dark = (ink & self.band_ink_bits[slot]) != 0;
        pack_ink_px(ink_rgb_for(dark), self.fmt)
    }

    /// 对 `slot` 内矩形 `r`（按带矩形裁界）逐行用缓存的 `under` 与 `mask` 经
    /// [`compose_row_u32`] 合成写回 fb。返回写入像素数。
    fn compose_band_rect(&self, slot: usize, r: gp::Rect, ink_px: u32) -> usize {
        let Some(cache) = self.band_cache.as_deref() else { return 0 };
        let (Some(b), Some(c)) = (self.bands[slot], self.carve[slot]) else { return 0 };
        if !c.two_layer {
            return 0;
        }
        let bx = b.rect.x as usize;
        let by = b.rect.y as usize;
        let bw = b.rect.w as usize;
        let x0 = (r.x as usize).max(bx);
        let x1 = ((r.x as u64 + r.w as u64).min((bx + bw) as u64).min(self.w as u64)) as usize;
        let y0 = (r.y as usize).max(by);
        let y1 = ((r.y as u64 + r.h as u64).min((by + c.rows) as u64).min(self.h as u64)) as usize;
        if x1 <= x0 || y1 <= y0 {
            return 0;
        }
        // SAFETY: cache 为共享只读切片，按字节读 mask 与按 u32 读 under 指向不交区间（plan_band_carve 保证）。
        let raw = unsafe {
            core::slice::from_raw_parts(cache.as_ptr() as *const u8, cache.len() * 4)
        };
        let w = self.w;
        let len = x1 - x0;
        let mut written = 0usize;
        for y in y0..y1 {
            let ry = y - by;
            let u_off = c.under_off + ry * w + x0;
            let m_off = c.mask_off + ry * w + x0;
            if u_off + len > cache.len() || m_off + len > raw.len() {
                break;
            }
            let under = &cache[u_off..u_off + len];
            let mask = &raw[m_off..m_off + len];
            // SAFETY: dst 落 fb 界内（y < self.h, x1 <= self.w）；cache 在独立堆段，无别名。
            let dst = unsafe {
                core::slice::from_raw_parts_mut(
                    (FB_VA as usize + y * self.stride + x0 * 4) as *mut u32,
                    len,
                )
            };
            written += compose_row_u32(dst, under, mask, ink_px);
        }
        written
    }

    /// 铺到边前台应用行抄进 `two_layer` 槽的 `under` 行并置覆盖位（整带宽度命中才置位；
    /// 局部更新抄进新像素、保留原覆盖位）。`band_cache == None` 时直接返回。
    fn e2e_under_row(&mut self, x0: usize, x1: usize, y: usize) {
        let Some(cache) = self.band_cache.as_deref_mut() else { return };
        let w = self.w;
        let bands = self.bands;
        let carve = self.carve;
        for slot in 0..BAND_SLOTS {
            let (Some(b), Some(c)) = (bands[slot], carve[slot]) else { continue };
            if !c.two_layer {
                continue;
            }
            let (bx, by, bw) = (b.rect.x as usize, b.rect.y as usize, b.rect.w as usize);
            if y < by || y >= by + c.rows {
                continue;
            }
            let cx0 = x0.max(bx);
            let cx1 = x1.min(bx + bw);
            if cx1 <= cx0 {
                continue;
            }
            let row_off = c.under_off + (y - by) * w;
            if row_off + w > cache.len() {
                continue;
            }
            let row = &mut cache[row_off..row_off + w];
            for cx in cx0..cx1 {
                let p = &self.bounce[(cx - x0) * 4..(cx - x0) * 4 + 4];
                row[cx] = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
            }
            if cx0 == bx && cx1 == bx + bw {
                under_cov_set(&mut self.under_cov[slot], y - by);
            }
        }
    }

    /// 非铺到边前台帧（桌面/带窗/旧窗/刷新）有像素落进 `two_layer` 带时，清掉该槽这一行的
    /// 覆盖位并置 `under_ok = false`（底层作废，等铺到边应用整行重写）。
    fn e2e_invalidate_row(&mut self, x0: usize, x1: usize, y: usize) {
        if self.band_cache.is_none() {
            return;
        }
        for slot in 0..BAND_SLOTS {
            let (Some(b), Some(c)) = (self.bands[slot], self.carve[slot]) else { continue };
            if !c.two_layer {
                continue;
            }
            let (bx, by, bw) = (b.rect.x as usize, b.rect.y as usize, b.rect.w as usize);
            if y < by || y >= by + c.rows {
                continue;
            }
            let cx0 = x0.max(bx);
            let cx1 = x1.min(bx + bw);
            if cx1 <= cx0 {
                continue;
            }
            under_cov_clear(&mut self.under_cov[slot], y - by);
            self.under_ok[slot] = false;
        }
    }

    /// vgpu 矩形集上传共尾：ramfb 返回 `usize::MAX`（诊断行口径）；空集不上传返回 0；
    /// 片数 ≤ `FLUSH_RECT_MAX` 逐片传，超帽传外接包络。
    fn vgpu_upload(&mut self, rects: &[gp::Rect]) -> usize {
        let Some(v) = self.vgpu.as_mut() else {
            return usize::MAX;
        };
        if rects.is_empty() {
            return 0;
        }
        if rects.len() <= FLUSH_RECT_MAX {
            return v.submit_frame(false, rects, rects.len());
        }
        let mut ex0 = u32::MAX;
        let mut ey0 = u32::MAX;
        let mut ex1 = 0u32;
        let mut ey1 = 0u32;
        for r in rects {
            if r.w == 0 || r.h == 0 {
                continue;
            }
            ex0 = ex0.min(r.x);
            ey0 = ey0.min(r.y);
            ex1 = ex1.max(r.x + r.w);
            ey1 = ey1.max(r.y + r.h);
        }
        if ex1 <= ex0 || ey1 <= ey0 {
            return 0;
        }
        let env = gp::Rect { x: ex0, y: ey0, w: ex1 - ex0, h: ey1 - ey0 };
        v.submit_frame(false, core::slice::from_ref(&env), 1)
    }

    /// SysInk 墨面帧处理（启动器提交的透明底系统符号覆盖率面）：
    /// 1. `targets`（FULL 旗按整屏）与每个 `two_layer` 带槽求交，逐行 `berry_vmo_read`
    ///    进 bounce，把每像素字节 3 写入该槽 `mask` 行（列取 fb 绝对 x）；
    /// 2. 槽 `under_ok` 为真 → 立刻用前台墨色经 [`compose_row_u32`] 重合成写回 fb 并记入
    ///    vgpu 上传集；`under_ok` 为假（桌面态/旧应用前台/底层未齐）→ 只存墨不上屏；
    /// 3. 把重合成过的矩形交 vgpu 上传；不做七点抽样；诊断行按系统面计。
    /// `band_cache == None` 时整段短路（只计诊断行）。
    fn blit_sys_ink(
        &mut self,
        hvmo: Handle,
        full: bool,
        targets: &[gp::Rect],
        r0: gp::Rect,
        surface_id: u32,
    ) -> (bool, bool, usize) {
        let mut upload = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; CLIP_OUT_MAX];
        let mut up_n = 0usize;
        let mut px_written = 0usize;
        if self.band_cache.is_some() {
            let bands = self.bands;
            let carve = self.carve;
            let w = self.w;
            for slot in 0..BAND_SLOTS {
                let (Some(b), Some(c)) = (bands[slot], carve[slot]) else { continue };
                if !c.two_layer {
                    continue;
                }
                let (bx, by, bw) = (b.rect.x as usize, b.rect.y as usize, b.rect.w as usize);
                let bh = c.rows;
                for r in targets {
                    let x0 = (r.x as usize).max(bx);
                    let y0 = (r.y as usize).max(by);
                    let x1 =
                        ((r.x as u64 + r.w as u64).min((bx + bw) as u64).min(w as u64)) as usize;
                    let y1 = ((r.y as u64 + r.h as u64)
                        .min((by + bh) as u64)
                        .min(self.h as u64)) as usize;
                    if x1 <= x0 || y1 <= y0 {
                        continue;
                    }
                    let len = (x1 - x0) * 4;
                    for y in y0..y1 {
                        let off = (y * self.stride + x0 * 4) as u64;
                        if berry_vmo_read(hvmo, self.bounce.as_mut_ptr(), off, len) != 0 {
                            eprintln!("guifbd: ink vmo_read fail @y={}", y);
                            return (false, false, 0);
                        }
                        let Some(cache) = self.band_cache.as_deref_mut() else { break };
                        let bytes_len = cache.len() * 4;
                        // SAFETY: cache 独占可变切片，写 mask_off + (y-by)*w + x0..x1 在界内。
                        let raw = unsafe {
                            core::slice::from_raw_parts_mut(
                                cache.as_mut_ptr() as *mut u8,
                                bytes_len,
                            )
                        };
                        let m_base = c.mask_off + (y - by) * w;
                        if m_base + x1 <= raw.len() {
                            for cx in x0..x1 {
                                raw[m_base + cx] = self.bounce[(cx - x0) * 4 + 3];
                            }
                        }
                    }
                    if self.under_ok[slot] {
                        let hit = gp::Rect {
                            x: x0 as u32,
                            y: y0 as u32,
                            w: (x1 - x0) as u32,
                            h: (y1 - y0) as u32,
                        };
                        let ink_px = self.slot_ink_px(slot);
                        px_written += self.compose_band_rect(slot, hit, ink_px);
                        if up_n < upload.len() {
                            upload[up_n] = hit;
                            up_n += 1;
                        }
                    }
                }
            }
        }
        let vg = self.vgpu_upload(&upload[..up_n]);
        let budget = self.diag_sys > 0 || self.diag_after > 0;
        if budget {
            if self.diag_sys > 0 {
                self.diag_sys -= 1;
            } else {
                self.diag_after -= 1;
            }
            let ft0 = upload.first().copied().unwrap_or(gp::Rect { x: 0, y: 0, w: 0, h: 0 });
            println!(
                "guifbd: F sid={:x} cls={:?} full={} k={} r0={},{}+{}+{} own=0 occ=0 o0=0,0+0+0 nt={} ft0={},{}+{}+{} px={} rp=0 vg={} smp={}/{} bp=0",
                surface_id,
                SurfaceClass::SysInk,
                full as u8,
                targets.len(),
                r0.x,
                r0.y,
                r0.w,
                r0.h,
                up_n,
                ft0.x,
                ft0.y,
                ft0.w,
                ft0.h,
                px_written,
                vg,
                SAMPLE_N,
                SAMPLE_N
            );
        }
        (true, true, SAMPLE_N)
    }

    /// 带缓存行抄录（SysFace/WinBand 路——blit 行循环内同拍调用）：行区间
    /// [x0,x1) ∩ 各带槽 rect 非空 → bounce 像素 u32 入缓存 + **补不透明键
    /// 0xFF**（guifbd blit 是无透明语义的原样字节拷——凡落 fb 行的像素已
    /// 呈现即不透明；berry-gfx pack 已丢 X 位且现网生产者全族 X 恒 0，不补
    /// 键则缓存全 A==0、重放恒零写。补键后重放像素集与原 fb 像素集严格一
    /// 致（零漂移）；批C 真 ARGB 生产者落地时由该刀翻转补键规则）。布局
    /// = slot×[`Srv::band_rows`]×fb_w + 带内行×fb_w + 列——列取 fb 绝对 x。
    /// 任一槽 ≥1 行首写打 `BANDC ok`（恰一次）。
    fn band_cache_row(&mut self, x0: usize, x1: usize, y: usize) {
        let Some(cache) = self.band_cache.as_deref_mut() else { return };
        let w = self.w;
        let bands = self.bands; // Copy 数组——避开与 cache 借用冲突
        let mut wrote = false;
        let mut wrote_rects =
            [(0u32, 0u32, 0u32, 0u32); BAND_SLOTS]; // (x, y, w, h)——本拍 seed 域
        let mut wrote_n = 0usize;
        for (slot, b) in bands.iter().enumerate() {
            let Some(b) = b else { continue };
            let (bx, by, bw, bh) =
                (b.rect.x as usize, b.rect.y as usize, b.rect.w as usize, b.rect.h as usize);
            // 行命中带行域（带高 ≤ BAND_H_CAP 由 plan_bands 形态帽保证；缓存行帽按帧宽分档
            // [`Srv::band_rows`]，高出行帽的行不进缓存）。
            if y < by || y >= by + bh || y - by >= self.band_rows {
                continue;
            }
            let cx0 = x0.max(bx);
            let cx1 = x1.min(bx + bw);
            if cx1 <= cx0 {
                continue;
            }
            let row = &mut cache[slot * self.band_rows * w + (y - by) * w..][..w];
            for cx in cx0..cx1 {
                let p = &self.bounce[(cx - x0) * 4..(cx - x0) * 4 + 4];
                row[cx] = 0xFF00_0000 | u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                wrote = true;
            }
            if wrote_n < wrote_rects.len() {
                wrote_rects[wrote_n] =
                    (cx0 as u32, y as u32, (cx1 - cx0) as u32, 1);
                wrote_n += 1;
            }
        }
        if wrote && !self.bandc_latched {
            self.bandc_latched = true;
            println!("BANDC ok");
            // seed 自验证拍（BANDR 触发源）：对刚 seed 的行域跑一次真实
            // band_replay（幂等——同像素回写零视觉漂移），每靴确定性验证
            // plan/rows/写全链。应用触发的重放不在此证：launcher 与 spawn
            // 应用共享 wm 队列应答互截仍在（urgent 缺陷另刀根治——本刀只
            // 治 guifbd 接线），app 首帧链随该刀解锁后再证。
            let mut rects = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::DAMAGE_MAX];
            let n = wrote_n.min(gp::DAMAGE_MAX);
            for (i, &(x, ry, rw, rh)) in wrote_rects[..n].iter().enumerate() {
                rects[i] = gp::Rect { x, y: ry, w: rw, h: rh };
            }
            self.band_replay(&rects, false);
        }
    }

    /// 带重放（AppCompat/WinApp 路——CPU blit 毕、vgpu submit_frame 前；
    /// 另 BANDC 首拍 seed 自验证同走此路）：lib `band_replay_plan` 对传入
    /// targets 求交（FULL 恒触发），逐带行 cache→fb（A==0 跳写在
    /// `replay_rows_u32`）。首写数 ≥1 打 `BANDR ok n=`（恰一次——现树
    /// 首触发 = seed 自验证拍；app 提交触发随 launcher×apps 共享队列互截
    /// 根治另刀解锁）。返回实际写入像素数。
    ///
    /// 2026-11-27 C2 起应用路传入的是**裁剪后的目标集**（遮挡集已把带窗
    /// 减掉）——带与它零交，重放恒零写；保留调用作第二道防线（遮挡集漏判
    /// 时仍由缓存把带像素压回去），不再是「应用先盖带、再靠重放还原」的主路。
    fn band_replay(&mut self, targets: &[gp::Rect], full: bool) -> usize {
        self.band_replay_inner(targets, full, false)
    }

    /// 带重放本体：`skip_two_layer = true` 时跳过已启用两层合成的带槽（铺到边前台应用
    /// 路——这些带行由应用画底层、抽样后再叠系统墨，绝不能让旧带缓存盖掉应用像素）；
    /// `skip_two_layer = false` 时逐字节保持旧行为（旧窗/AppCompat/BANDC 自验证）。
    fn band_replay_inner(&mut self, targets: &[gp::Rect], full: bool, skip_two_layer: bool) -> usize {
        let Some(cache) = self.band_cache.as_deref_mut() else { return 0 };
        let bands = self.bands; // Copy 数组——避开与 cache 借用冲突
        let carve = self.carve;
        let mut plan =
            [(0usize, gp::Rect { x: 0, y: 0, w: 0, h: 0 }); BAND_SLOTS * gp::DAMAGE_MAX + 2];
        let n = band_replay_plan(
            targets,
            targets.len(),
            full,
            self.w as u32,
            self.h as u32,
            &bands,
            &mut plan,
        );
        let mut writes = 0usize;
        for &(slot, r) in &plan[..n] {
            if skip_two_layer && carve[slot].is_some_and(|c| c.two_layer) {
                continue;
            }
            let Some(b) = bands[slot].as_ref() else { continue };
            let band_y = b.rect.y as usize;
            let (rx, ry) = (r.x as usize, r.y as usize);
            for y in ry..ry + r.h as usize {
                // 行下标高出缓存行帽的带行没有缓存（那一槽只靠遮挡集），不重放。
                if y - band_y >= self.band_rows {
                    continue;
                }
                let off = slot * self.band_rows * self.w + (y - band_y) * self.w + rx;
                let src = &cache[off..off + r.w as usize];
                // SAFETY: dst = fb 行切片（y<self.h、rx+r.w≤w 由 plan 界内
                // 保证；映射幅 = ceil_page(stride×h)——blit 行循环同口径；
                // 逐像素覆写无别名：cache 是独立堆段非 fb 映射）。
                let dst = unsafe {
                    core::slice::from_raw_parts_mut(
                        (FB_VA as usize + y * self.stride + rx * 4) as *mut u32,
                        r.w as usize,
                    )
                };
                writes += replay_rows_u32(dst, src);
            }
        }
        if writes > 0 && !self.bandr_latched {
            self.bandr_latched = true;
            println!("BANDR ok n={}", writes);
        }
        writes
    }

    /// present 域分发：七 op（刀4 起 + FRAME_TIMING）；一切拒面 close 随行
    /// handle 后 1B 应答（A3-b——send 即 take，不 close 即泄漏）。
    fn handle_present(&mut self, ch: Handle, msg: &[u8], hs: &[Handle]) {
        match gp::parse_present_req(msg) {
            Some(gp::PresentReq::Getinfo) => {
                if !hs.is_empty() {
                    close_all(hs);
                    st_rep(ch, gp::ST_BAD);
                    return;
                }
                // ver 2/1/3（wire 域版本——非本服务覆盖面；present v2 =
                // 刀4 OP_FRAME_TIMING，hdi v3 = 刀1 OP_PANEL_CAPS——刷新率
                // 体系规范 §4-4）；格式面 v1
                // 单格式：32bpp RGBX 族（ramfb Bgrx=1，Rgbx 同族）→
                // FMT_XRGB8888 位——R/B 通道序 v1 wire 不建模（gfxdemo
                // 同源 Bgrx 构造，直拷零转换）；max_credits = 帽真值。
                let rep = gp::GetinfoRep {
                    version_present: gp::VER_PRESENT,
                    version_input: 1,
                    version_hdi: gp::VER_HDI,
                    format_bits: gp::FMT_XRGB8888,
                    display_w: self.w as u32,
                    display_h: self.h as u32,
                    max_credits: gp::CREDITS_MAX,
                };
                let mut out = [0u8; gp::PRESENT_REP_MAX];
                let n = gp::encode_getinfo_rep(&mut out, &rep);
                send_rep(ch, &out[..n]);
            }
            Some(gp::PresentReq::Submit {
                surface_id,
                buffer_id,
                flags,
                rate_hint,
                target_present_ns,
                rects,
                rect_count,
            }) => {
                self.submit(
                    ch,
                    hs,
                    buffer_id,
                    flags,
                    rate_hint,
                    target_present_ns,
                    &rects,
                    rect_count,
                    surface_id,
                );
            }
            Some(gp::PresentReq::FrameCallback { frame_token }) => {
                if !hs.is_empty() {
                    close_all(hs);
                    st_rep(ch, gp::ST_BAD);
                    return;
                }
                // token 环校验（8 槽覆盖最旧；0 哨兵）；未命中 → ST_NOENT
                // 1B 烘焙线。
                let mut hit: Option<gp::FrameTimingRep> = None;
                for rec in &self.tokens {
                    if rec.frame_token == frame_token && rec.frame_token != 0 {
                        hit = Some(*rec);
                    }
                }
                match hit {
                    Some(rec) => {
                        // 环命中即已终态（PRESENTED / DISCARDED——P2 压弃
                        // 面）：按环旗分形应答，不 park。
                        // present_seq = 谱系现值——console 共享抬高，
                        // **禁断言精确值**（A2-b）。
                        let status = if rec.flags & gp::FRAME_TIMING_F_DISCARDED != 0 {
                            gp::FRAME_DISCARDED
                        } else {
                            gp::FRAME_PRESENTED
                        };
                        let rep = gp::FrameDoneRep {
                            status,
                            credits: (CREDITS - self.held_n) as u8,
                            present_seq: self.present_seq,
                            presented_ns: rec.presented_ns,
                        };
                        let mut out = [0u8; 16];
                        let n = gp::encode_frame_done_rep(&mut out, &rep);
                        send_rep(ch, &out[..n]);
                    }
                    None => {
                        // 环未命中 + 在途同 token = latch 未到——park 到呈现
                        // （latch_fire/squash 届时应答；单车位占用 → ST_BUSY
                        // ——客户端串行等一帧恒无碰撞）。桌面揭幕在途的那一帧
                        // 同样算在途（揭幕末步原样呈现届时应答）。
                        let inflight = self.pending.as_ref().map_or(false, |p| p.token == frame_token)
                            || self.reveal.as_ref().map_or(false, |r| r.frame.token == frame_token);
                        if inflight {
                            if self.cb_park.is_some() {
                                st_rep(ch, gp::ST_BUSY);
                            } else {
                                self.cb_park = Some(ch);
                                self.cb_park_token = frame_token;
                            }
                        } else {
                            st_rep(ch, gp::ST_NOENT);
                        }
                    }
                }
            }
            Some(gp::PresentReq::FrameTiming { frame_token }) => {
                if !hs.is_empty() {
                    close_all(hs);
                    st_rep(ch, gp::ST_BAD);
                    return;
                }
                // 刀4 P3：非阻塞时序真相查询——token 环共源（与 FRAME_
                // CALLBACK 同环同哨兵）；未命中 → ST_NOENT 1B（同烘焙线）。
                let mut hit: Option<gp::FrameTimingRep> = None;
                for rec in &self.tokens {
                    if rec.frame_token == frame_token && rec.frame_token != 0 {
                        hit = Some(*rec);
                    }
                }
                match hit {
                    None => st_rep(ch, gp::ST_NOENT),
                    Some(rec) => {
                        let mut out = [0u8; 28];
                        let n = gp::encode_frame_timing_rep(&mut out, &rec);
                        send_rep(ch, &out[..n]);
                    }
                }
            }
            Some(gp::PresentReq::ReleaseWait) => {
                if !hs.is_empty() {
                    close_all(hs);
                    st_rep(ch, gp::ST_BAD);
                    return;
                }
                // P2：在途帧持别名未呈现——RELEASE 须待 latch（防 latch 前
                // buffer 重写撕帧）；park 到呈现（单车位占用 → ST_BUSY）。
                // 桌面揭幕在途的帧同样持别名未呈现——同停车。
                if self.pending.is_some() || self.reveal.is_some() {
                    if self.rel_park.is_some() {
                        st_rep(ch, gp::ST_BUSY);
                    } else {
                        self.rel_park = Some(ch);
                    }
                    return;
                }
                // 帧外别名重挂：在途别名全量随应答迁回客户端（≤ CREDITS=2
                // ≤ RELEASE_MAX=4——encode 帽结构性不越）；空表 = count 0
                // 合法应答（幂等面）。
                let k = self.held_n;
                let mut ids = [0u32; gp::RELEASE_MAX];
                let mut hs_out = [0u32; gp::RELEASE_MAX];
                for i in 0..k {
                    ids[i] = self.held[i].0;
                    hs_out[i] = self.held[i].1;
                }
                self.held_n = 0;
                let mut out = [0u8; 4 + 4 * gp::RELEASE_MAX];
                match gp::encode_release_rep(&mut out, &ids[..k]) {
                    Some(n) => send_rep_handles(ch, &out[..n], &hs_out[..k]),
                    None => trap(), // k ≤ 2 恒 ≤ 帽；防御面
                }
            }
            Some(gp::PresentReq::Vote { sticky, scene, min_hz, max_hz, preferred_hz }) => {
                if !hs.is_empty() {
                    close_all(hs);
                    st_rep(ch, gp::ST_BAD);
                    return;
                }
                // 刀3 §6：票入仲裁器（A1 入槽替换 + 即时裁决——事件不积
                // streak，升档随拍确认）。
                let now = now_ns();
                let d = self.arb.on_vote(
                    now,
                    self.quiet_now(now),
                    gp::arbiter::Ballot {
                        sticky: sticky != 0,
                        intent: scene,
                        min_hz,
                        max_hz,
                        preferred_hz,
                    },
                );
                self.arb_exec(d);
                st_rep(ch, gp::ST_OK);
            }
            Some(gp::PresentReq::PowerMode { mode }) => {
                if !hs.is_empty() {
                    close_all(hs);
                    st_rep(ch, gp::ST_BAD);
                    return;
                }
                // Reserve delivery of each OFF boundary on the ordered PM
                // link before committing the infallible arbiter transition.
                // A full queue must never silently strand a sleeping PM.
                let now = now_ns();
                let off = mode == gp::POWER_OFF;
                let previous = self.watch_level_stamp;
                let edge = self.watch_level_stamp.is_some() && off != self.watch_asleep();
                if edge {
                    // Never abandon a parked waiter or an unsquashable VMO.
                    // Refuse the transition before notifying PM, not after.
                    if (off && (self.pending.is_some() || self.vb_parked)) || !self.publish_level(off, now) {
                        st_rep(ch, gp::ST_BUSY);
                        return;
                    }
                }
                let d = self.arb.on_power_mode(now, self.quiet_now(now), mode);
                self.arb_exec(d);
                if edge {
                    self.vb_scheduled = false;
                    self.p6_last_scan_ns = 0;
                    if off {
                        self.watch_timeouts = 0;
                    } else if let Some(start) = previous {
                        println!("BDS watch resumed start={start} end={now} timeouts={}", self.watch_timeouts);
                    }
                    // Preserve ownership of a registered event but disarm its
                    // cadence until the display is explicitly enabled again.
                    if !off && self.vb_armed {
                        self.p6_last_scan_ns = now;
                        self.vsync_schedule();
                    }
                }
                st_rep(ch, gp::ST_OK);
            }
            Some(gp::PresentReq::InputPulse) => {
                if !hs.is_empty() {
                    close_all(hs);
                    st_rep(ch, gp::ST_BAD);
                    return;
                }
                // 刀3 A6：脉冲即活动（停帧破除取证）→ boost 起臂立即升
                //（绕 streak）。任何持 present 端的观察者可发——v1 = 客户
                // 端输入环，inputd 直连挂 extras 抬帽刀。
                let now = now_ns();
                let d = self.arb.on_activity(now);
                self.arb_exec(d);
                let d = self.arb.on_input_pulse(now, false);
                self.arb_exec(d);
                st_rep(ch, gp::ST_OK);
            }
            None => {
                // 野帧（截断/尾随/未知 op）——坏客户端不得杀服务。
                close_all(hs);
                st_rep(ch, gp::ST_BAD);
            }
        }
    }

    /// SUBMIT 入途拍的分类（契约 C6）：lib `classify_surface` 七档之上加一条
    /// 回退——wid 不在快照且 wm 面已接入（Active ∧ 收过快照）→ 返回
    /// (Hidden, 暂缓=true)，由 `tick_latch` 按表新鲜度裁决：表可能滞后才续等，
    /// 快照新鲜就当场按 Hidden 呈现；wm 面未接入或半路关闭 → 仍按 AppCompat
    /// 兼容档呈现（没有表就没有 C6，零回归）。
    fn classify_now(&self, surface_id: u32) -> (SurfaceClass, bool) {
        match classify_surface(surface_id, &self.wm.entries, self.wm.count) {
            SurfaceClass::Unknown if self.wm.state == WmPrivState::Active && self.wm.wmsub_latched => {
                (SurfaceClass::Hidden, true)
            }
            SurfaceClass::Unknown => (SurfaceClass::AppCompat, false),
            c => (c, false),
        }
    }

    /// SUBMIT：刀6 P2 统一管线——target_present_ns = 0 / latch 已过 =
    /// **即时呈现**（P1 blit-at-SUBMIT 降格为深度 1 特例，旧客户端零扰
    /// 动）；target 未来 = 记帧入途，latch 拍（≤ target 的最大网格点 /
    /// P6 扫描点）呈现。深度 1：新 P2 压弃旧 P2（UNSQUASHABLE 除外 →
    /// ST_BUSY）。C6 暂缓帧（wid 不在旧快照）一律走入途管线（即时面也让
    /// 位给表新鲜度门——见 `tick_latch`）。
    fn submit(&mut self, ch: Handle, hs: &[Handle], buffer_id: u32, flags: u8,
              rate_hint: u8, target_present_ns: u64,
              rects: &[gp::Rect; gp::DAMAGE_MAX], rect_count: usize, surface_id: u32) {
        // 随行恰 1 buffer VMO 别名（rights ⊆ 源集——dup 只紧不松）。
        if hs.len() != 1 {
            close_all(hs);
            st_rep(ch, gp::ST_BAD);
            return;
        }
        if self.watch_asleep() {
            close_all(hs);
            st_rep(ch, gp::ST_BUSY);
            return;
        }
        let hvmo = hs[0];
        // 几何门：SUBMIT 无 stride 域 → v1 假定 buffer 与 fb 同几何同
        // stride（gfxdemo 同源构造；容量面 vmo_get_size 执法）。
        let mut sz = 0u64;
        if !(cfg!(target_arch = "x86_64") && frame_lease_name(hvmo)) && (berry_vmo_get_size(hvmo, &mut sz) != 0 || sz < (self.stride * self.h) as u64) {
            let _ = berry_handle_close(hvmo);
            st_rep(ch, gp::ST_BAD);
            return;
        }
        let full = flags & gp::SUBMIT_F_DAMAGE_FULL != 0;
        // 「无 damage 不提交」两条 ST_BAD 立法（§2）：K>0∧FULL 同设 /
        // K=0∧无 FULL——wire 层不拦（合法帧），服务端拒面。
        if (rect_count > 0 && full) || (rect_count == 0 && !full) {
            let _ = berry_handle_close(hvmo);
            st_rep(ch, gp::ST_BAD);
            return;
        }
        // credits = 在途未 RELEASE 别名数（满 → ST_FULL 1B；拒面同样
        // close 随行别名——A3-b）。
        if self.held_n >= CREDITS {
            let _ = berry_handle_close(hvmo);
            st_rep(ch, gp::ST_FULL);
            return;
        }
        // P2 压弃门：在途 UNSQUASHABLE 帧挡新帧（深度 1 不可排队——
        // ST_BUSY；拒面 close 随行）。
        if self.pending.as_ref().map_or(false, |p| p.unsquashable) {
            let _ = berry_handle_close(hvmo);
            st_rep(ch, gp::ST_BUSY);
            return;
        }
        let now = now_ns();
        // verbose 文字面停绘条件二：收到第一张整幅 present（契约 §8；与环里
        // `LAUNCH ok` 行先到者停）。桌面首帧由启动器的 present 覆盖整屏，在它
        // 之前屏上一直是日志、没有黑帧。
        if full {
            let stopped = self.blog.as_mut().and_then(|bl| bl.stop_if_due(true));
            if let Some(why) = stopped {
                self.blog_off_line(why);
            }
        }
        // latch 拍点裁决（P2/P6 分面）。
        // E0/E1 are instant-cut thresholds from the receipt projection. Do
        // not defer them to a refresh lattice; E2+ keeps the existing vsync
        // scheduler and its frame budget.
        let latch_ns = if self.tier.effects.tier as u8 <= 1 {
            now
        } else if target_present_ns == 0 {
            now // 无目标 = 尽快（P1 语义直通——latch 已过即即时）
        } else if self.panel.per_frame() {
            // P6 扫描点 = max(上一扫描 + min_interval, target)——帧就绪
            // 即上墙（首扫 p6_last_scan_ns=0 → floor= min_interval，target
            // 主导 = 逐帧锁相）。
            self.panel.scan_point(self.p6_last_scan_ns, target_present_ns)
        } else {
            self.vsync_schedule(); // latch 须拍驱动（armed/parked 可双空）
            self.latch_point(target_present_ns)
        };
        // 刀3 A7 + 刀4 A10（两域任一指示节拍快于现档 → dense——周期真值
        // 取 panel 在飞窗现行节拍）：SUBMIT 即活动 + 预告，与即时/入途
        // 分面无关。
        let d = self.arb.on_activity(now);
        self.arb_exec(d);
        let cur_hz = self.panel.hz();
        let dense = (rate_hint != 0 && (rate_hint as u16) > cur_hz)
            || (target_present_ns != 0
                && self.last_hint_target_ns != 0
                && target_present_ns > self.last_hint_target_ns
                && target_present_ns - self.last_hint_target_ns < self.panel.period_ns());
        if target_present_ns != 0 {
            self.last_hint_target_ns = target_present_ns;
        }
        let d = self.arb.on_present_hint(now, self.quiet_now(now), dense);
        self.arb_exec(d);
        self.submit_seq = gp::next_frame_token(self.submit_seq);
        let token = self.submit_seq;
        // 批B/C6：入途拍按本地快照分类（分类冻结在入途拍 = 与应答同拍语义；
        // 呈现拍由 lib `plan_targets` 复查带窗帧的自窗——已摘或已隐藏即按
        // Hidden 空集呈现；暂缓帧例外，见表新鲜度门）。
        let (class, defer_table) = self.classify_now(surface_id);
        // 开机双模式 G4（桌面揭幕）：启动器首个 SysFace 全帧 SUBMIT 到达——若
        // 还没收到终态事件就先喂一条 Terminal——之后这一帧扣在揭幕状态机里
        // （补满 → 7 步 α 混合 → 末步原样 blit 并应答 FRAME_CALLBACK，见
        // `tick_reveal`）；token 照常应答（启动器阻塞等 FRAME_CALLBACK，不会
        // 再来第二帧；别的客户端的帧照常走下面的路）。splash 面没起或已
        // 关闭、揭幕已在途 → 不扣，走现役路径。
        if full && !defer_table && class == SurfaceClass::SysFace && self.reveal.is_none() {
            let take = self.splash.as_mut().map_or(false, |sp| {
                if sp.is_closed() {
                    false
                } else {
                    sp.begin_reveal(now);
                    true
                }
            });
            if take {
                self.squash_pending();
                let mut rcopy = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::DAMAGE_MAX];
                rcopy[..rect_count].copy_from_slice(&rects[..rect_count]);
                self.held[self.held_n] = (buffer_id, hvmo);
                self.held_n += 1;
                self.reveal = Some(RevealRun {
                    step: RevealStep::new(now),
                    frame: PendingFrame {
                        feedback_target: 0, // exclude splash reveal
                        token,
                        vmo: hvmo,
                        full,
                        rects: rcopy,
                        rect_count,
                        class,
                        surface_id,
                        latch_ns: now,
                        unsquashable: false,
                        await_table: false,
                        held_gate: false,
                        await_chk_ns: now,
                        await_until_ns: now,
                        await_grace: 0,
                    },
                });
                let mut out = [0u8; 8];
                let n = gp::encode_submit_ack(&mut out, token);
                send_rep(ch, &out[..n]);
                return;
            }
        }
        // 契约 S10 表新鲜度门（模块头注）：入途拍表可能滞后（通知已排到未拉 / 拉表在途）而这一帧
        // 的分类要看表 → 不当场呈现，走暂缓管线（token 照常应答——中继不因它等），
        // `tick_latch` 表新鲜即按新快照呈现、帽到拿手里的表呈现。wm 面未接入 = 没有遮挡集，不扣。
        let held_gate = !defer_table
            && self.wm.state == WmPrivState::Active
            && table_lagging(self.wm.dirty, self.wm.get_inflight, false)
            && class_reads_table(class);
        let feedback_target = if target_present_ns >= now && !self.panel.per_frame() {
            target_present_ns
        } else {
            0
        };
        if latch_ns <= now && !defer_table && !held_gate {
            // —— 即时呈现（P1 特例）：blit + 抽样 + 回执环 + 应答 ——
            // （带裁剪/vgpu 钩子/带缓存/带重放统一在 blit_and_sample 共尾
            //——分类先于可变借用落局部。）
            let Some((presented_ns, all_pass, n_pass)) = guifbd::completion::after_blit(
                self.panel.per_frame(), now,
                || self.blit_and_sample(hvmo, full, &rects, rect_count, class, surface_id),
                now_ns,
            ) else {
                let _ = berry_handle_close(hvmo);
                st_rep(ch, gp::ST_BAD);
                return;
            };
            self.present_seq = self.present_seq.wrapping_add(1);
            self.publish_frame(feedback_target, presented_ns);
            // 刀4 P3 五元组：呈现归属拍 = 下一将拍点全点序（panel.next_seq
            // ——与 vblank 事件 seq 同域，T6 一号到底）；refresh = 呈现时
            // 面板周期；flags = PRESENTED 恒置（即时面无弃帧）+ FULL 位。
            let rec = gp::FrameTimingRep {
                frame_token: token,
                presented_ns,
                seq: self.panel.next_seq(),
                refresh_ns: self.panel.period_ns() as u32,
                flags: gp::FRAME_TIMING_F_PRESENTED
                    | if full { gp::FRAME_TIMING_F_FULL } else { 0 },
            };
            self.tokens[token as usize % TOKEN_RING] = rec;
            self.held[self.held_n] = (buffer_id, hvmo);
            self.held_n += 1;
            self.gfxf_check(all_pass, n_pass);
            self.cc_track(presented_ns);
            // 8B token 应答（blit 已完成——应答即呈现，credits 剩余随
            // FRAME_CALLBACK 面）。
            let mut out = [0u8; 8];
            let n = gp::encode_submit_ack(&mut out, token);
            send_rep(ch, &out[..n]);
            return;
        }
        // —— P2 入途：压弃旧帧 + 记帧 + 入 held + 应答 token（呈现走
        // latch 面——FRAME_CALLBACK/RELEASE_WAIT 届时 parking）。
        self.squash_pending();
        let mut rcopy = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::DAMAGE_MAX];
        rcopy[..rect_count].copy_from_slice(&rects[..rect_count]);
        self.pending = Some(PendingFrame {
            feedback_target,
            token,
            vmo: hvmo,
            full,
            rects: rcopy,
            rect_count,
            class,
            surface_id,
            latch_ns,
            unsquashable: flags & gp::SUBMIT_F_UNSQUASHABLE != 0,
            await_table: defer_table || held_gate,
            held_gate,
            await_chk_ns: now,
            await_until_ns: now + AWAIT_TABLE_CAP_NS,
            await_grace: defer_table as u8,
        });
        self.held[self.held_n] = (buffer_id, hvmo);
        self.held_n += 1;
        let mut out = [0u8; 8];
        let n = gp::encode_submit_ack(&mut out, token);
        send_rep(ch, &out[..n]);
    }

    /// damage 裁剪 CPU blit + 遮挡裁剪 + 带缓存双写 / 两层带合成 + 7 点抽样对拍 +
    /// vgpu 上传（P1 即时面与 P2 latch 呈现面共尾；几何单源 = lib [`plan_targets`]——
    /// 契约 C2/C6 的四段推导与呈现拍复查都在那里，本函数只执行它算出的矩形集）。
    /// 返回 (读成败, 抽样全过, 过数)：读失败 = 致命（即时面拒帧/latch 面弃帧——调用方
    /// 分面处置）；抽样失配 = 验证仪表 loud 不拦。
    ///
    /// 三条路的写序（vgpu 上传统一放在抽样与叠墨之后，旧路只读 fb 换序无害）：
    /// - **SysInk 帧**：直走 [`Self::blit_sys_ink`]——与 `two_layer` 带求交、读字节 3
    ///   入 `mask` → 若槽 `under_ok` 则按前台墨色 `compose_row_u32` 写回 fb → vgpu 上传
    ///   重合成矩形；不做七点抽样。
    /// - **铺到边前台 WinApp 帧**（带 `WM_WIN_F_EDGE_TO_EDGE` 且 `fg_e2e` 匹配本
    ///   `surface_id`）：CPU blit 并把落入 `two_layer` 带的行抄进 `under` 置覆盖位 →
    ///   非 `two_layer` 槽照走 `band_replay`（`two_layer` 槽跳过）→ **7 点抽样对拍**
    ///   （此时 fb 与 VMO 逐字节相同，抽样必须在叠墨前）→ 刷新 `under_ok` 并对本帧抄过
    ///   的行（刚就绪槽为整带）做 `compose_row_u32` 写回 fb → vgpu 上传（设备看到叠墨后
    ///   的像素）。
    /// - **旧窗 / AppCompat / SysFace / WinBand / InternalRefresh 帧**：CPU blit
    ///   （SysFace/WinBand 同拍抄旧带缓存；落入 `two_layer` 带的行清覆盖位与 `under_ok`）
    ///   → 旧 `band_replay`（AppCompat/WinApp）→ 7 点抽样对拍 → vgpu 上传。旧路逐字节不变。
    ///
    /// 抽样 7 点全取裁后集内、**全部照比，带内点不跳**：铺到边帧抽样在叠墨之前、
    /// SysFace/WinBand 路不带重放、旧应用路裁后集与带零交，裁后集内 fb 与 VMO 逐字节
    /// 相同——带内点失配恰是遮挡集漏判或重放越界的报警。
    fn blit_and_sample(
        &mut self,
        hvmo: Handle,
        full: bool,
        rects: &[gp::Rect; gp::DAMAGE_MAX],
        rect_count: usize,
        class: SurfaceClass,
        surface_id: u32,
    ) -> (bool, bool, usize) {
        self.feedback_visible = false;
        let fbw = self.w as u32;
        let fbh = self.h as u32;
        let fullrect = gp::Rect { x: 0, y: 0, w: fbw, h: fbh };
        let targets: &[gp::Rect] = if full {
            core::slice::from_ref(&fullrect)
        } else {
            &rects[..rect_count.min(gp::DAMAGE_MAX)]
        };
        let r0 = targets.first().copied().unwrap_or(gp::Rect { x: 0, y: 0, w: 0, h: 0 });
        // SysInk 墨面帧不经 plan_targets 与抽样，走专门的两层掩码写入与重合成路。
        if class == SurfaceClass::SysInk {
            return self.blit_sys_ink(hvmo, full, targets, r0, surface_id);
        }
        // 当前带集（窗口带与 fallback 带都算——SysFace 带行归属与抽样标注都用它）。
        let mut band_rects = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; BAND_SLOTS];
        let mut band_n = 0usize;
        for b in self.bands.iter().flatten() {
            band_rects[band_n] = b.rect;
            band_n += 1;
        }
        // 目标集推导（lib 纯函数；工作区 ClipScratch 1.3 KB 与输出 0.5 KB 都在
        // 本帧栈上——上一笔同处的局部数组约 1.1 KB，净增约 0.8 KB）。
        let (band_top, band_bot) = band_geometry(self.w, self.h);
        let mut sc = ClipScratch::new();
        let mut final_storage = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; CLIP_OUT_MAX];
        let plan = plan_targets(
            class,
            surface_id,
            targets,
            &self.wm.entries,
            self.wm.count,
            fbw,
            fbh,
            band_top,
            band_bot,
            &band_rects[..band_n],
            &mut sc,
            &mut final_storage,
        );
        // 呈现拍生效的分类（带窗帧自窗已摘/已隐藏 → Hidden）。
        let class = plan.class;
        let own_idx = plan.own;
        let occ_n = plan.occ_n;
        let final_n = plan.final_n;
        self.feedback_visible = final_n != 0 && !plan.overflow;
        if plan.overflow && !self.diag_overflow_loud {
            self.diag_overflow_loud = true;
            eprintln!("guifbd: clip overflow (pieces dropped) cls={:?}", class);
        }
        let final_targets: &[gp::Rect] = &final_storage[..final_n];
        // 铺到边前台应用判定：带缓存启用 ∧ WinApp ∧ 自窗带铺到边旗 ∧ 前台 id 匹配本帧。
        let e2e_fg = self.band_cache.is_some()
            && class == SurfaceClass::WinApp
            && own_idx.is_some_and(|i| gp::wm_win_edge_to_edge(&self.wm.entries[i]))
            && self.fg_e2e.is_some_and(|(id, _)| id == surface_id);
        // 批B 带缓存双写面（SysFace/WinBand 路）：行落 fb 后同拍从 bounce
        // 抄录（保 A 位——fb pack 已丢 alpha 禁从 fb 抓；缓存像素 = 客户端
        // 原始 ARGB u32）。
        let cache_write = matches!(class, SurfaceClass::SysFace | SurfaceClass::WinBand);
        let mut px_written = 0usize;
        for r in final_targets {
            let x0 = r.x as usize;
            let y0 = r.y as usize;
            let x1 = (r.x as usize + r.w as usize).min(self.w);
            let y1 = (r.y as usize + r.h as usize).min(self.h);
            if x1 <= x0 || y1 <= y0 || x0 >= self.w || y0 >= self.h {
                continue; // 界外/零面积 rect：裁剪空集跳过
            }
            let len = (x1 - x0) * 4;
            px_written += (x1 - x0) * (y1 - y0);
            for y in y0..y1 {
                let off = (y * self.stride + x0 * 4) as u64;
                if berry_vmo_read(hvmo, self.bounce.as_mut_ptr(), off, len) != 0 {
                    eprintln!("guifbd: blit vmo_read fail @y={}", y);
                    return (false, false, 0);
                }
                // SAFETY: 目标界内（上取 min(w,h) 裁剪；映射幅 =
                // ceil_page(stride×h)——px() 同口径）；len ≤ ROW_BOUNCE_MAX
                // （x1-x0 ≤ w=800）。
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        self.bounce.as_ptr(),
                        (FB_VA as usize + off as usize) as *mut u8,
                        len,
                    );
                }
                if cache_write {
                    self.band_cache_row(x0, x1, y);
                }
                if e2e_fg {
                    self.e2e_under_row(x0, x1, y);
                } else {
                    self.e2e_invalidate_row(x0, x1, y);
                }
            }
        }
        // 批B 带重放（AppCompat/WinApp 路）：CPU blit 毕、抽样前——铺到边前台帧跳过
        // two_layer 槽（避免旧带缓存盖掉应用底层），旧窗与非 two_layer 槽照旧重放。
        let rp = if matches!(class, SurfaceClass::AppCompat | SurfaceClass::WinApp) {
            self.band_replay_inner(final_targets, false, e2e_fg)
        } else {
            0
        };
        // ② 抽样对拍（交叉核验强于复算期望——§7-⑤；挪到叠墨与 vgpu 上传之前：铺到边
        // 应用此时 fb 尚未叠墨、与 VMO 逐字节相同；旧路只读 fb 换序无害）：SAMPLE_N 点
        // 全落裁后集内（第 i 点取 final_targets[i%K]——A5-b），px() 读回 vs vmo_read 同
        // 坐标，四个字节全比。失配 = 服务端 bug → eprintln loud（标记缺失 = smoke FAIL），
        // 不拦应答（抽样 = 验证仪表非协议门）。带内点照比不跳；`bp` 计带内抽样点数。
        let mut n_pass = 0usize;
        let mut all_pass = true;
        let mut bp = 0usize;
        if final_targets.is_empty() {
            n_pass = SAMPLE_N; // 空集合法帧：抽样面空转全过
        }
        for i in 0..SAMPLE_N {
            if final_targets.is_empty() {
                break;
            }
            let r = &final_targets[i % final_targets.len()];
            // 采样点 = rect 内 (i+1)/(SAMPLE_N+1) 分位（u32 乘加无溢出面：
            // rect ≤ 界内值域）；分母 = SAMPLE_N+1 ⇒ 分位 <1 恒严格内点
            //（A5-b 对任意合法几何封闭——分母勿改 SAMPLE_N 否则尾点取
            // rect 尾缘外假失配）；clamp 到 fb 界内（防御野 rect——px()
            // 界内前提）。
            let sx = ((r.x as u64 + r.w as u64 * (i as u64 + 1) / (SAMPLE_N as u64 + 1)) as usize)
                .min(self.w - 1);
            let sy = ((r.y as u64 + r.h as u64 * (i as u64 + 1) / (SAMPLE_N as u64 + 1)) as usize)
                .min(self.h - 1);
            if point_in_any(&band_rects, band_n, sx as u32, sy as u32) {
                bp += 1;
            }
            let want = px(self.stride, sx, sy);
            let mut b4 = [0u8; 4];
            let off = (sy * self.stride + sx * 4) as u64;
            if berry_vmo_read(hvmo, b4.as_mut_ptr(), off, 4) != 0
                || u32::from_le_bytes(b4) != want
            {
                all_pass = false;
                eprintln!(
                    "guifbd: sample mismatch @{},{} got={:x} want={:x}",
                    sx,
                    sy,
                    u32::from_le_bytes(b4),
                    want
                );
            } else {
                n_pass += 1;
            }
        }
        // ③ 两层叠墨（仅铺到边前台帧，在抽样之后、vgpu 上传之前）：
        // 刷新各 two_layer 槽的 under_ok；刚从假翻真的槽合成整带（补齐分帧写满的前半带），
        // 原本就绪的槽只合成 final_targets ∩ band.rect（本帧抄过的区间）。
        let mut extra_rects = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; BAND_SLOTS];
        let mut extra_n = 0usize;
        if e2e_fg {
            let full_covered = final_n == 1 && final_targets[0] == fullrect;
            for slot in 0..BAND_SLOTS {
                let (Some(b), Some(c)) = (self.bands[slot], self.carve[slot]) else { continue };
                if !c.two_layer {
                    continue;
                }
                let was_ok = self.under_ok[slot];
                if !was_ok && under_cov_full(&self.under_cov[slot], c.rows) {
                    self.under_ok[slot] = true;
                    if self.e2e_ready_loud & (1u8 << slot) == 0 {
                        self.e2e_ready_loud |= 1u8 << slot;
                        println!("guifbd: e2e under ready slot={} wid={}", slot, surface_id);
                    }
                }
                if !self.under_ok[slot] {
                    continue;
                }
                let ink_px = self.slot_ink_px(slot);
                if !was_ok {
                    // 刚就绪：整带叠墨；非整屏帧把整带矩形补进 vgpu 上传集。
                    self.compose_band_rect(slot, b.rect, ink_px);
                    if !full_covered {
                        extra_rects[extra_n] = b.rect;
                        extra_n += 1;
                    }
                } else {
                    for r in final_targets {
                        self.compose_band_rect(slot, *r, ink_px);
                    }
                }
            }
        }
        // ④ B1-b/v2：vgpu 帧提交钩子——移至抽样与叠墨之后（设备侧看到叠墨后的像素；
        // 旧路只读 fb 换序无害）。ramfb 相 None 短路返回 usize::MAX；空集不上传。
        let vg = if extra_n == 0 {
            self.vgpu_upload(final_targets)
        } else {
            let mut merged = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; CLIP_OUT_MAX + BAND_SLOTS];
            merged[..final_n].copy_from_slice(final_targets);
            merged[final_n..final_n + extra_n].copy_from_slice(&extra_rects[..extra_n]);
            self.vgpu_upload(&merged[..final_n + extra_n])
        };
        // 有帽的常驻可观测行（GUI 根修第一轮定因用，帽满即静默）：来源
        // surface、呈现拍生效分类、full、原始矩形数与首矩形、自窗在表、遮挡
        // 片数与首片、裁后片数与首片、写入像素数、重放写数、vgpu 上传片数、
        // 抽样过数与其中带内点数。
        let is_sys = matches!(class, SurfaceClass::SysFace | SurfaceClass::InternalRefresh);
        let budget = if is_sys { self.diag_sys > 0 || self.diag_after > 0 } else { self.diag_app > 0 };
        if budget {
            if is_sys {
                if self.diag_sys > 0 {
                    self.diag_sys -= 1;
                } else {
                    self.diag_after -= 1;
                }
            } else {
                self.diag_app -= 1;
                self.diag_after = DIAG_AFTER_APP;
            }
            let o0 = plan.occ0;
            let ft0 = final_targets.first().copied().unwrap_or(gp::Rect { x: 0, y: 0, w: 0, h: 0 });
            println!(
                "guifbd: F sid={:x} cls={:?} full={} k={} r0={},{}+{}+{} own={} occ={} o0={},{}+{}+{} nt={} ft0={},{}+{}+{} px={} rp={} vg={} smp={}/{} bp={}",
                surface_id,
                class,
                full as u8,
                targets.len(),
                r0.x,
                r0.y,
                r0.w,
                r0.h,
                own_idx.is_some() as u8,
                occ_n,
                o0.x,
                o0.y,
                o0.w,
                o0.h,
                final_n,
                ft0.x,
                ft0.y,
                ft0.w,
                ft0.h,
                px_written,
                rp,
                vg,
                n_pass,
                SAMPLE_N,
                bp
            );
        }
        (true, all_pass, n_pass)
    }

    /// 首帧标记共尾（∧ 抽样全过 ∧ console_full_n≥1——FBW ok 回流自身
    /// pipe 的结构保证——console 已有 FULL 记账才证明两路同屏）。
    fn gfxf_check(&mut self, all_pass: bool, n_pass: usize) {
        if !self.gfxf && all_pass && n_pass == SAMPLE_N && self.console_full_n >= 1 {
            self.gfxf = true;
            println!("GFXF ok n={}", n_pass);
        }
    }

    // —— 开机双模式（契约 2026-11-30 §2/§8）：开机面节拍 / 桌面揭幕 / 文字面 ——

    /// 续用序的收尾（见 `vio_takeover` 尾注）：装载器那份资源到了时刻就撤，只做一次。
    /// 帧批平时只在下一次发帧前回收，发过帧之后在途数恒非零——所以到期时先把那一批
    /// 收掉（到期时刻在接管一秒之后，那一批早已答完，一读即中），环空了再发这条同步
    /// 命令（同步命令不许与异步批共用环）。提交通道已死就不撤了（同步命令会等到帽）。
    fn unref_tick(&mut self, now: u64) {
        let Some(due) = self.vgpu.as_ref().and_then(|v| v.unref_at_ns) else { return };
        if now < due {
            return;
        }
        let Some(v) = self.vgpu.as_mut() else { return };
        if v.dead {
            v.unref_at_ns = None;
            return;
        }
        if !v.reap() {
            return; // 收批失败：reap 已置 dead，下一拍走上面的分支把到期时刻清掉
        }
        v.unref_at_ns = None;
        if !v.unref_loader_resource() {
            eprintln!("guifbd: vgpu live adopt unref loader resource failed");
        }
    }

    /// 开机面每拍（服务环顶、`tick_latch` 之后；deadline 臂见 [`Self::boot_deadline`]）：
    /// 揭幕在途 → 揭幕状态机（补满拍或一步混合）；否则 splash 面读事件环（16
    /// 毫秒节流）+ tick + 条区增量重画；verbose 面跟随（16 毫秒节流）+ 心跳 +
    /// 停绘判据一。没起面 / 已关闭 / 未到点 = 零工作。
    fn tick_boot(&mut self) {
        let now = now_ns();
        self.unref_tick(now);
        if self.proof_pending {
            self.proof_tick(now);
        }
        if self.reveal.is_some() {
            self.tick_reveal(now);
        } else {
            let dirty = match self.splash.as_mut() {
                Some(sp) if !sp.is_closed() => {
                    sp.poll(now);
                    sp.tick(now, fb_bytes(self.stride, self.h))
                }
                _ => None,
            };
            if let Some(d) = dirty {
                self.push_dirty(&d);
            }
        }
        self.blog_tick(now);
    }

    /// 揭幕状态机（`RevealStep` 纯步进；画与提交在这里）：
    /// - **补满拍**：`Splash::tick_reveal` 整形者 tick 并重画条（推脏区）；
    ///   整形者 Done 且最短可见已满 → 进混合（步 1 立即开始）。
    /// - **混合步**：到点画第 k 步（k = 1..=7；一个 16.7 毫秒节拍一步），画完
    ///   第一步超 40 毫秒（tcg 形）或 7 步走完 → 末步原样 blit（`present_frame`）
    ///   并应答；否则排下一步。状态机由 deadline 驱动，不在环里睡。
    fn tick_reveal(&mut self, now: u64) {
        let phase = match self.reveal.as_ref() {
            Some(r) => r.step.phase,
            None => return,
        };
        match phase {
            Phase::Fill => {
                let dirty = match self.splash.as_mut() {
                    Some(sp) => sp.tick_reveal(now, fb_bytes(self.stride, self.h)),
                    None => None,
                };
                if let Some(d) = dirty {
                    self.push_dirty(&d);
                }
                let ready = match self.splash.as_ref() {
                    Some(sp) => {
                        // 补满走完（整形者 Done）或到安全帽（`fill_over`）且最短可见已满 → 进混合。
                        (sp.shaper_state() == ShaperState::Done || sp.fill_over(now))
                            && sp.reveal_at_ms().map_or(true, |t| ns_to_ms(now) >= t)
                    }
                    None => true,
                };
                if ready {
                    if let Some(r) = self.reveal.as_mut() {
                        r.step.fill_done(now);
                    }
                }
            }
            Phase::Blend => {
                let Some(step) = self.reveal.as_ref().and_then(|r| r.step.blend_due(now)) else { return };
                let Some((vmo, full, rects, n)) = self.reveal.as_ref().map(|r| (r.frame.vmo, r.frame.full, r.frame.rects, r.frame.rect_count)) else { return };
                let t0 = now_ns();
                let ok = self.blend_step(step, vmo, full, &rects, n);
                let elapsed = now_ns().saturating_sub(t0);
                let done = !ok || self.reveal.as_mut().map_or(true, |r| r.step.step_done(t0, elapsed));
                if done {
                    self.reveal_finish();
                }
            }
            Phase::Done => self.reveal_finish(),
        }
    }

    /// 揭幕一步 α 混合（第 k 步，k = 1..=7）：对提交矩形逐行读源缓冲（经行
    /// 弹舱，一次读满弹舱的若干行）、按 `blend_px` 合进 fb、再推 TRANSFER +
    /// FLUSH（ramfb 相不推——fb 即屏）。源读失败 = 本步作废（loud 一次）、
    /// 返回 false 让调用方直接走末步原样 blit（揭幕照常完成）。像素语义见
    /// lib `blend_px` 注：源当不透明 XRGB、第 k 步源占 k/8。
    fn blend_step(&mut self, k: u32, hvmo: Handle, full: bool, rects: &[gp::Rect; gp::DAMAGE_MAX], rect_count: usize) -> bool {
        let fbw = self.w as u32;
        let fbh = self.h as u32;
        let fullrect = gp::Rect { x: 0, y: 0, w: fbw, h: fbh };
        let targets: &[gp::Rect] = if full {
            core::slice::from_ref(&fullrect)
        } else {
            &rects[..rect_count.min(gp::DAMAGE_MAX)]
        };
        // 裁进屏内（与 blit 路同构交域语义）。
        let mut vr = [vgp::Rect::new(0, 0, 0, 0); FLUSH_RECT_MAX];
        let mut nsrc = 0usize;
        for r in targets.iter().take(FLUSH_RECT_MAX) {
            vr[nsrc] = vgp::Rect::new(r.x, r.y, r.w, r.h);
            nsrc += 1;
        }
        let mut cl = [vgp::Rect::new(0, 0, 0, 0); FLUSH_RECT_MAX];
        let Some((kept, _env)) = rects_clip_into(&mut cl, &vr[..nsrc], fbw, fbh) else { return false };
        if kept == 0 {
            return false; // 空集：没什么可混，直接末步
        }
        let stride_px = self.stride / 4;
        let rows_per = (ROW_BOUNCE_MAX / self.stride).max(1);
        let fb = fb_pixels(self.stride, self.h);
        for r in &cl[..kept] {
            let (x0, y0) = (r.x as usize, r.y as usize);
            let (x1, y1) = ((r.x + r.width) as usize, (r.y + r.height) as usize);
            let mut y = y0;
            while y < y1 {
                let rows = rows_per.min(y1 - y);
                let len = rows * self.stride;
                if berry_vmo_read(hvmo, self.bounce.as_mut_ptr(), (y * self.stride) as u64, len) != 0 {
                    if !self.blend_loud {
                        self.blend_loud = true;
                        eprintln!("guifbd: reveal blend vmo_read fail @y={}", y);
                    }
                    return false;
                }
                for ry in 0..rows {
                    let sbase = ry * self.stride;
                    let dbase = (y + ry) * stride_px;
                    for x in x0..x1 {
                        let o = sbase + x * 4;
                        let s = u32::from_le_bytes([self.bounce[o], self.bounce[o + 1], self.bounce[o + 2], self.bounce[o + 3]]);
                        fb[dbase + x] = blend_px(fb[dbase + x], s, k);
                    }
                }
                y += rows;
            }
        }
        if let Some(v) = self.vgpu.as_mut() {
            v.submit_frame(full, rects, rect_count);
        }
        true
    }

    /// 揭幕收尾：末步原样呈现（与现役提交路径逐字节同、带缓存 seed 与 7 点
    /// 抽样、FRAME_CALLBACK/RELEASE_WAIT 届时应答）；随后开机面关闭（G5）。
    fn reveal_finish(&mut self) {
        let Some(run) = self.reveal.take() else { return };
        let RevealRun { step: _, frame } = run;
        let now = now_ns();
        self.present_frame(frame, now);
        if let Some(sp) = self.splash.as_mut() {
            sp.close();
            // 自证两行延后打（[`Self::proof_tick`]）：收尾这一刻 DESKTOP 终态记录多半
            // 还在 16 毫秒读节流里，立刻打时刻表就少最后一格。
            self.proof_pending = true;
            self.proof_due_ns = now.saturating_add(PROOF_WAIT_NS);
        }
    }

    /// 开机面自证两行（恰一次）：揭幕收尾后每拍再读一次环，读到 DESKTOP（28）或到点
    /// （800 毫秒兜底——启动器没投终态也要打）即打。第一行是记账：ev = 事件环读到的
    /// 条数、fed = 喂进整形者的、drop = 号不在词表或本形态不进表的、rej = 整形者拒收的
    /// （越界或坏真实量，恒 0 才对）、t0 = 首帧时刻、reveal = 揭幕收尾时刻（毫秒，同一
    /// 钟）、pm = 末笔千分率；第二行是每个阶段号最近一条记录的时刻——对拍串口标记与
    /// 剖面实测用。两行都是小写 kebab、不带 ` ok`、与 markers 五表互非子串（宿主测试钉板）。
    fn proof_tick(&mut self, now: u64) {
        let Some(sp) = self.splash.as_mut() else {
            self.proof_pending = false;
            return;
        };
        sp.poll_proof(now);
        if sp.last_t_ms()[28] == 0 && now < self.proof_due_ns {
            return;
        }
        self.proof_pending = false;
        let reveal_ns = self.proof_due_ns.saturating_sub(PROOF_WAIT_NS);
        let mut pbuf = [0u8; 160];
        let pn = guifbd::bootface::proof_line_into(&sp.proof(reveal_ns), &mut pbuf);
        if pn > 0 {
            println!("{}", core::str::from_utf8(&pbuf[..pn]).unwrap_or("bootface: ev=?"));
        }
        let mut ebuf = [0u8; 512];
        let en = guifbd::bootface::bootev_line_into(sp.last_t_ms(), &mut ebuf);
        if en > 0 {
            println!("{}", core::str::from_utf8(&ebuf[..en]).unwrap_or("bootev: ?"));
        }
    }

    /// 推开机面的一拍脏区（条区间、字模区各一块——一批发车：K×TRANSFER +
    /// 1×FLUSH 包络；ramfb 相 None 短路，fb 即屏）。
    fn push_dirty(&mut self, d: &DirtyRects) {
        if d.n == 0 {
            return;
        }
        if let Some(v) = self.vgpu.as_mut() {
            v.submit_frame(false, &d.rects, d.n);
        }
    }

    /// verbose 文字面一拍：跟随（整幅搬或只画脏行）与心跳各出一拍脏区（同拍
    /// 都有就一批发车——最多两块 TRANSFER 加一个 FLUSH 包络；poll 擦掉旧心跳
    /// 时 heartbeat 同拍把它画回来，不闪）；停绘判据一（环里出现 `LAUNCH ok`
    /// 行）先到先停。
    fn blog_tick(&mut self, now: u64) {
        let mut dirty: [Option<gp::Rect>; 2] = [None, None];
        if let Some(bl) = self.blog.as_mut() {
            if bl.active() {
                let fb = fb_pixels(self.stride, self.h);
                dirty[0] = bl.poll(now, fb);
                dirty[1] = bl.heartbeat(now, fb);
            }
        }
        let mut rects = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; 2];
        let mut n = 0usize;
        for r in dirty.into_iter().flatten() {
            rects[n] = r;
            n += 1;
        }
        if n > 0 {
            if let Some(v) = self.vgpu.as_mut() {
                v.submit_frame(false, &rects, n);
            }
        }
        let stopped = self.blog.as_mut().and_then(|bl| bl.stop_if_due(false));
        if let Some(why) = stopped {
            self.blog_off_line(why);
        }
    }

    /// 文字面停绘自证行（G7；只在 verbose 形打一次）：
    /// `bootlog face off why=launch|present rows=N scrolls=S max_ms=M`。
    fn blog_off_line(&mut self, why: StopWhy) {
        if let Some(bl) = self.blog.as_ref() {
            println!("{}{} rows={} scrolls={} max_ms={}", LINE_OFF, why.label(), bl.rows(), bl.scrolls, bl.max_ms);
        }
    }

    /// 开机面的 deadline 臂（只在开机面活跃期间）：splash 常规拍 = 距上拍一个
    /// 节拍；揭幕补满拍同上、混合步 = 下一步时刻；verbose = 距上次读口一个
    /// 节流周期。全不活跃 → `None`（零唤醒不变量回位）。
    fn boot_deadline(&self) -> Option<u64> {
        let mut d: Option<u64> = None;
        let mut arm = |x: u64| d = Some(d.map_or(x, |o| o.min(x)));
        match self.reveal.as_ref() {
            Some(r) => match r.step.phase {
                Phase::Fill => {
                    if let Some(sp) = self.splash.as_ref() {
                        arm(sp.next_tick_ns());
                    }
                }
                Phase::Blend => arm(r.step.next_ns),
                // Done 不臂：它只在 `step_done` 返回真的同一拍出现，`tick_reveal` 随即 `reveal_finish`
                // 把 `reveal` 取走——收尾要是挪出同一拍，这里就没有唤醒、揭幕挂死。
                Phase::Done => {}
            },
            None => {
                if let Some(sp) = self.splash.as_ref() {
                    if !sp.is_closed() && !sp.is_revealing() {
                        arm(sp.next_tick_ns());
                    }
                }
            }
        }
        if let Some(bl) = self.blog.as_ref() {
            if bl.active() {
                arm(bl.next_poll_ns());
            }
        }
        if self.proof_pending {
            arm(self.proof_due_ns);
        }
        d
    }

    /// hdi 域分发：四 op 退化形（软 vsync；wire 零改动——§7-②）。
    fn handle_hdi(&mut self, ch: Handle, msg: &[u8], hs: &[Handle]) {
        match msg.first() {
            Some(&gp::OP_REG_VBLANK) => match gp::parse_reg_vblank_req(msg) {
                Some(1) => {
                    // 使能形：随行恰 1 event（客户端自建、SIGNAL 权随行）。
                    if hs.len() != 1 {
                        close_all(hs);
                        st_rep(ch, gp::ST_BAD);
                        return;
                    }
                    if self.watch_asleep() {
                        close_all(hs);
                        st_rep(ch, gp::ST_BUSY);
                        return;
                    }
                    if self.vb_ev != 0 {
                        let _ = berry_handle_close(self.vb_ev); // 重注册覆盖
                    }
                    self.vb_ev = hs[0];
                    self.vb_armed = true;
                    // 刀3 A7：vsync 需求即活动——停帧破除取证先于排点。
                    let d = self.arb.on_activity(now_ns());
                    self.arb_exec(d);
                    // P6 首听众锚（与 park_vblank 同款）：重扫窗起算。
                    if self.panel.per_frame() && self.p6_last_scan_ns == 0 {
                        self.p6_last_scan_ns = now_ns();
                    }
                    self.vsync_schedule();
                    st_rep(ch, gp::ST_OK);
                }
                Some(0) => {
                    // 关闭形（A3-d①）：close 存量 + close 本次随行（客户端
                    // 无法重发已迁出的 handle——随行者一律收下即关；宽收
                    // nh∈{0,1}，多余按拒面关）。
                    if self.vb_ev != 0 {
                        let _ = berry_handle_close(self.vb_ev);
                        self.vb_ev = 0;
                    }
                    close_all(hs);
                    self.vb_armed = false;
                    if !self.vb_parked {
                        self.vb_scheduled = false; // 双空撤点（零唤醒回位）
                        // 刀3 A7：撤点即静默判拍（此后无拍——on_time 面评估；
                        // 停帧证据行在席）。
                        let now = now_ns();
                        let d = self.arb.on_time(now, self.quiet_now(now));
                        self.arb_exec(d);
                    }
                    st_rep(ch, gp::ST_OK);
                }
                _ => {
                    close_all(hs);
                    st_rep(ch, gp::ST_BAD);
                }
            },
            Some(&gp::OP_VBLANK_WAIT) if gp::parse_vblank_wait_req(msg).is_some() => {
                self.park_vblank(ch, hs, false);
            }
            // 刀2 事件面（§4-4）：等拍点三元组——VBLANK_WAIT 同车位同纪律，
            // 应答 24B 三元组（16B GOLDEN 面不动）。
            Some(&gp::OP_VBLANK_TIMING) if gp::parse_vblank_timing_req(msg).is_some() => {
                self.park_vblank(ch, hs, true);
            }
            Some(&gp::OP_PREPARE) => match gp::parse_prepare_req(msg) {
                Some(req) => self.prepare(ch, hs, req),
                None => {
                    close_all(hs);
                    st_rep(ch, gp::ST_BAD);
                }
            },
            Some(&gp::OP_COMMIT) => {
                match gp::parse_commit_req(msg) {
                    Some((slot, target)) => {
                        if !hs.is_empty() {
                            close_all(hs);
                            st_rep(ch, gp::ST_BAD);
                            return;
                        }
                        // 未 PREPARE 槽 = 引用不存在（parse 已帽 <2 拒掉
                        // 越帽野值——界内未 PREPARE 属 slot 无效非畸形；
                        // ST_NOENT wire 立法 guiproto :88-89，FRAME_CALLBACK
                        // token 空查同款对称）。
                        if self.slots[slot as usize].vmo == 0 {
                            st_rep(ch, gp::ST_NOENT);
                            return;
                        }
                        // P5 §7：在途帧在案 → ST_BUSY（深度 1 管线——
                        // SUBMIT/COMMIT 同队列互斥）。
                        if self.pending.is_some() {
                            st_rep(ch, gp::ST_BUSY);
                            return;
                        }
                        // 提交即活动（A7——呈现管线动，同 SUBMIT 面）。
                        let now = now_ns();
                        let d = self.arb.on_activity(now);
                        self.arb_exec(d);
                        let latch_ns = if target == 0 {
                            now // 无目标 = 尽快（即时呈现）
                        } else if self.panel.per_frame() {
                            self.panel.scan_point(self.p6_last_scan_ns, target)
                        } else {
                            self.vsync_schedule();
                            self.latch_point(target)
                        };
                        if latch_ns <= now {
                            // 即时呈现：槽 VMO 全幅 blit + 呈现时戳 +
                            // P5C 一次性证据 + 谱系抬高（无 token 域——
                            // 回执环不记，帧时序查询面不适用 P5）。
                            // P5 面（hdi 槽呈现）无 surface 域——refresh
                            // 语义逐字保真：不裁带（带裁剪是 present 域
                            // surface 语义）。批B 起显式传 InternalRefresh
                            //（不再冒用 0xFFFF 值域）：槽内容属任意应用
                            // ——不写带缓存（防 P5 污染）、不重放。
                            let result = guifbd::completion::after_blit(
                                self.panel.per_frame(), now,
                                || self.blit_and_sample(
                                    self.slots[slot as usize].vmo,
                                    true,
                                    &[gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::DAMAGE_MAX],
                                    0,
                                    SurfaceClass::InternalRefresh,
                                    SID_P5,
                                ),
                                now_ns,
                            );
                            if let Some((stamp, all_pass, n_pass)) = result {
                                let (presented_ns, _seq) = self.present_stamp(stamp);
                                self.present_seq = self.present_seq.wrapping_add(1);
                                self.slots[slot as usize].commit_target = target;
                                if !self.p5c_seen {
                                    self.p5c_seen = true;
                                    println!("P5C ok latch={}", presented_ns);
                                }
                                self.gfxf_check(all_pass, n_pass);
                                self.cc_track(presented_ns);
                                if self.rel_park.is_some() {
                                    self.answer_release();
                                }
                                st_rep(ch, gp::ST_OK);
                            } else {
                                // 读失败 = loud + 拒答（槽内容客户端可见可
                                // 重试；谱系不动）。
                                eprintln!("guifbd: commit blit fail slot={}", slot);
                                st_rep(ch, gp::ST_BAD);
                            }
                            return;
                        }
                        // 入途（token=0 = P5 面——无回执域；槽 VMO 借读不
                        // 迁权，槽复用竞态面 = latch 读失败 loud 弃）。
                        self.slots[slot as usize].commit_target = target;
                        self.pending = Some(PendingFrame {
                            feedback_target: 0,
                            token: 0,
                            vmo: self.slots[slot as usize].vmo,
                            full: true,
                            rects: [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::DAMAGE_MAX],
                            rect_count: 0,
                            // P5 面（hdi 槽呈现）无 surface 域——不裁带
                            //（refresh 语义逐字保真；InternalRefresh 口径
                            // 同即时面：不缓存不重放）。
                            class: SurfaceClass::InternalRefresh,
                            surface_id: SID_P5,
                            latch_ns,
                            unsquashable: false,
                            await_table: false,
                            held_gate: false,
                            await_chk_ns: 0,
                            await_until_ns: 0,
                            await_grace: 0,
                        });
                        st_rep(ch, gp::ST_OK);
                    }
                    None => {
                        close_all(hs);
                        st_rep(ch, gp::ST_BAD);
                    }
                }
            }
            // 面板能力宣告（§4-4）：Tiered = 档位表全量（class + 首启阶段
            // 入行——v2 形；min/max 取全表极值，声明序非升序）/ FreeRange
            // = 空档位表 + 区间 {1..=480, gran 1, per_frame, vrr capable}
            //（§3.2 仿真宣告）。当前档两态同报。flags/vrr 取 PanelCfg 真值
            //（内核 fw_cfg 旋钮面——freerange:per_frame / tiered:vrr），
            // 不再服务端硬编码。无随行 handle、无副作用。
            Some(&gp::OP_PANEL_CAPS) if gp::parse_panel_caps_req(msg).is_some() => {
                if !hs.is_empty() {
                    close_all(hs);
                    st_rep(ch, gp::ST_BAD);
                    return;
                }
                let cfg = self.panel.cfg();
                let (flags, vrr) = (
                    if cfg.per_frame { gp::PANEL_FLAG_PER_FRAME } else { 0 },
                    cfg.vrr,
                );
                let rep = match cfg.model {
                    gp::RATE_MODEL_FREERANGE => gp::PanelCapsRep {
                        version: 2,
                        rate_model: gp::RATE_MODEL_FREERANGE,
                        flags,
                        min_hz: gp::softpanel::FREERANGE_MIN_HZ,
                        max_hz: gp::softpanel::FREERANGE_MAX_HZ,
                        granularity_hz: gp::softpanel::FREERANGE_GRAN_HZ,
                        vrr,
                        current_hz: self.panel.hz(),
                        current_period_ns: self.panel.period_ns() as u32,
                        current_phase_ns: 0,
                        tiers: [gp::PanelTier {
                            hz: 0,
                            class: 0,
                            stage: 0,
                            period_ns: 0,
                        }; gp::PANEL_TIERS_MAX],
                        n_tiers: 0,
                    },
                    _ => {
                        let mut tiers = [gp::PanelTier {
                            hz: 0,
                            class: 0,
                            stage: 0,
                            period_ns: 0,
                        }; gp::PANEL_TIERS_MAX];
                        for (i, t) in gp::softpanel::TIERS.iter().enumerate() {
                            tiers[i] = gp::PanelTier {
                                hz: t.hz,
                                class: t.class,
                                stage: t.stage,
                                period_ns: t.period_ns as u32,
                            };
                        }
                        // min/max = 档位表首尾语义（§4-4）——TIERS 声明序
                        // 非升序（产品→测试→LTPO），取全表极值。
                        let (mut min_hz, mut max_hz) = (u16::MAX, 0u16);
                        for t in gp::softpanel::TIERS.iter() {
                            min_hz = min_hz.min(t.hz);
                            max_hz = max_hz.max(t.hz);
                        }
                        gp::PanelCapsRep {
                            version: 2,
                            rate_model: gp::RATE_MODEL_TIERED,
                            flags,
                            min_hz,
                            max_hz,
                            granularity_hz: 0,
                            vrr,
                            current_hz: self.panel.hz(),
                            current_period_ns: self.panel.period_ns() as u32,
                            current_phase_ns: 0,
                            tiers,
                            n_tiers: gp::softpanel::TIERS.len() as u8,
                        }
                    }
                };
                let mut out = [0u8; gp::PANEL_CAPS_REP_MAX];
                let n = gp::encode_panel_caps_rep(&mut out, &rep);
                send_rep(ch, &out[..n]);
            }
            _ => {
                close_all(hs);
                st_rep(ch, gp::ST_BAD);
            }
        }
    }

    /// PREPARE：槽记账 + 存 VMO 别名 + 应答 slot + 空置 fence（v1 永不
    /// 置位——异步后端刀接管面）。
    fn prepare(&mut self, ch: Handle, hs: &[Handle], req: gp::PrepareReq) {
        if hs.len() != 1 {
            close_all(hs);
            st_rep(ch, gp::ST_BAD);
            return;
        }
        let hvmo = hs[0];
        // format 是**值**非位域（§3.5-6）：v1 单格式面（FMT_XRGB8888——
        // GETINFO 注同源）；不在集 → ST_UNSUPPORTED（拒面 close 随行）。
        if req.format != gp::FMT_XRGB8888 {
            let _ = berry_handle_close(hvmo);
            st_rep(ch, gp::ST_UNSUPPORTED);
            return;
        }
        // 槽策略：先空槽；无空槽且几何同 → 覆盖重用（close 旧别名——
        // A3-d② 槽复用生命周期）；否则 ST_FULL（拒面 close 随行）。
        let mut slot: Option<usize> = None;
        for i in 0..SLOTS {
            if self.slots[i].vmo == 0 {
                slot = Some(i);
                break;
            }
        }
        if slot.is_none() {
            for i in 0..SLOTS {
                if self.slots[i].w == req.width
                    && self.slots[i].h == req.height
                    && self.slots[i].stride == req.stride
                {
                    let _ = berry_handle_close(self.slots[i].vmo);
                    slot = Some(i);
                    break;
                }
            }
        }
        let Some(i) = slot else {
            let _ = berry_handle_close(hvmo);
            st_rep(ch, gp::ST_FULL);
            return;
        };
        let mut fence: Handle = 0;
        if berry_event_create(0, &mut fence) != 0 {
            // 内核对象面枯竭 = 服务端资源死（非客户端错）——loud 自陷。
            eprintln!("guifbd: fence create failed");
            trap();
        }
        self.slots[i] = Slot {
            vmo: hvmo,
            w: req.width,
            h: req.height,
            stride: req.stride,
            commit_target: 0,
        };
        let mut out = [0u8; 4];
        let n = gp::encode_prepare_rep(&mut out, i as u8);
        // fence 随应答迁给客户端（出生信号全零 = 空置）。
        send_rep_handles(ch, &out[..n], &[fence]);
    }
}

// ==========================================================================
// B1-b+c：vgpu 后端 guest 面（virtio-gpu 2D 控制队列驱动）
// ==========================================================================

/// 控制队列 qsize（整环落一页——berry-virtio 单页承诺；QEMU QueueNumMax
/// 远大于此）。
const VIO_QSIZE: u16 = 16;
/// framebuffer 资源 id（v1 单资源单 scanout；多资源/动态分辨率挂 v2）。复位
/// 初始化建 1 号；续用装载器留下的活设备时另建 2 号（1 号还在扫描输出上，
/// 切换之前两份并存）——实例里记的是自己那一份（`Vgpu::res`）。
const VIO_RES: u32 = 1;
const VIO_RES_ADOPT: u32 = guifbd::RES_ADOPT;
/// 续用序验通那一条命令的等应答帽。常态设备在门铃返回前就答完（微秒级）；
/// 帽只在「设备看着是活的、其实续不上」时走到——显示服务崩溃后被监督重启，
/// 队列早被上一个实例用到了别的序号，设备把首个缓冲当成积压而自断、不应答。
/// 50 毫秒是「宿主一忙设备侧就是毫秒级」的十倍，又远短于复位路的 10 秒帽。
const VIO_ADOPT_CAP_NS: u64 = 50_000_000;
/// scanout id（QEMU `max_outputs` 默认 1——单屏）。
const VIO_SCANOUT: u32 = 0;
/// 控制队列 qidx（QEMU `virtio_gpu_device_realize`：ctrl=0/cursor=1——v1
/// 只启用 ctrl，spec 允许不协商 cursor）。
const VIO_CTRLQ: u32 = 0;
/// DMA VMO 幅：page0 = virtqueue 整环、page1 = 命令/响应/间接表三缓冲。
const VIO_DMA_LEN: u64 = 2 * 4096;
/// used ring 轮询帽（超帽 = 传输层断：同步命令回 None、帧回收停刷，都不杀服务）。
/// 等法见 [`Vgpu::wait_used`]——先紧凑轮询再一步一睡，自旋窗与步长是 lib 的
/// [`guifbd::WAIT_SPIN_NS`] 与 [`guifbd::WAIT_SLEEP_STEP_NS`]。
const VIO_POLL_CAP_NS: u64 = 10_000_000_000;
/// 复位等待的睡眠步长（等状态位归零——vblk 同值同义）。
const VIO_POLL_STEP_NS: u64 = 1_000_000;
/// 接管完成之后多久撤掉装载器那份资源（见 `vio_takeover` 尾注）：那时桌面已经起来。
const UNREF_DELAY_NS: u64 = 1_000_000_000;
/// STATUS 复位回读帽（真机复位 ms 级；QEMU 同步即 0——vblk 同值）。
const VIO_RESET_CAP_NS: u64 = 1_000_000_000;

// SAFETY: 调用方单线程（main 顺序流 + serve poll-first 单线——fsmgr 惯例），
// 独占窗；static 免大栈帧（vblk 同款）。avail.idx 状态留 RING 暂存跨命令续用。
static mut VIO_RING: [u8; 4096] = [0; 4096];
/// 命令帧暂存（≤64B：最大 TRANSFER_TO_HOST_2D 56B；ATTACH_BACKING v1 单
/// entry 48B）。
static mut VIO_CMD: [u8; 64] = [0; 64];
/// 响应读回暂存（RESP_CAP = 408B）。
static mut VIO_RESP: [u8; RESP_CAP] = [0; RESP_CAP];
/// 间接描述符表暂存（CHAIN_MAX×16B）。
static mut VIO_IND: [u8; CHAIN_MAX * vio::DESC_SZ] = [0; CHAIN_MAX * vio::DESC_SZ];
/// v2 批命令暂存（FRAME_CMD_MAX×ACMD_SZ——编帧在 statics，落 DMA 前的
/// staging；与设备处理上帧重叠 = 2-deep 流水的 CPU 半）。
static mut VIO_ACMD: [u8; FRAME_CMD_MAX * ACMD_SZ] = [0; FRAME_CMD_MAX * ACMD_SZ];
/// v2 批间接表暂存（每命令 2 entry × 16B）。
static mut VIO_AIND: [u8; FRAME_CMD_MAX * 2 * vio::DESC_SZ] =
    [0; FRAME_CMD_MAX * 2 * vio::DESC_SZ];
/// v2 回执桶读回暂存（每命令 24B）。
static mut VIO_ARESP: [u8; FRAME_CMD_MAX * vgp::RESP_OK_NODATA_SZ] =
    [0; FRAME_CMD_MAX * vgp::RESP_OK_NODATA_SZ];

/// 占用槽寄存器基（u32 字指针——偏移一律 `/4` 进字单位，vblk 同款）。
fn vio_regs(slot: usize) -> *mut u32 {
    (VIRTIO_MMIO_VA + (slot * VIRTIO_MMIO_STRIDE) as u64) as *mut u32
}

fn vio_rd(regs: *mut u32, off: usize) -> u32 {
    // SAFETY: 窗口经交接序保证已映射（Device-nGnRnE）；对齐 u32 volatile 读。
    unsafe { core::ptr::read_volatile((regs as *const u32).add(off / 4)) }
}

fn vio_wr(regs: *mut u32, off: usize, v: u32) {
    // SAFETY: 同上；volatile 写（Device-nGnRnE，写不合并）。
    unsafe { core::ptr::write_volatile(regs.add(off / 4), v) }
}

/// 扫 32 槽找 virtio-gpu（did=16、占用槽 ver=2——vprobe 形态，S1 实录
/// §2.2；勿绑死槽号，设备落位随 -device 顺序漂移）。**无设备 → None 静默**
/// （ramfb 红线：无设备相零输出）；窗几何破缺/legacy gpu 槽 → 单行诊断 +
/// None（屏走 ramfb 保活，gpu 相 `FB ok vgpu` 缺席 = smoke FAIL loud）。
fn vio_scan() -> Option<usize> {
    let base = VIRTIO_MMIO_VA as *const u32;
    for slot in 0..VIRTIO_MMIO_SLOTS {
        // SAFETY: 交接序保证整窗已映射；只读 ID 头四字（RO 无副作用）。
        let regs = unsafe { base.add(slot * (VIRTIO_MMIO_STRIDE / 4)) };
        let magic = unsafe { core::ptr::read_volatile(regs) };
        if magic != vio::mmio::MAGIC_VAL {
            eprintln!("guifbd: vgpu slot {} bad magic={:#x}", slot, magic);
            return None;
        }
        let did = unsafe { core::ptr::read_volatile(regs.add(2)) };
        if did != vio::mmio::DEVICE_ID_GPU {
            continue; // 空槽/blk/net/input 合法同席（分类认领，vprobe 先例）
        }
        let ver = unsafe { core::ptr::read_volatile(regs.add(1)) };
        if ver != vio::mmio::VERSION_MODERN {
            eprintln!("guifbd: vgpu slot {} ver={}（须 force-legacy=false）", slot, ver);
            return None;
        }
        return Some(slot); // 首 gpu 槽（v1 单设备；多 gpu 挂 v2）
    }
    None
}

/// modern 协商（vblk `negotiate` 直改）：复位 → ACK|DRIVER → 特性两页读 →
/// 收 INDIRECT_DESC（页 0 bit28——QEMU `indirect_desc` 默认 on，S1 §2.1）
/// + VERSION_1（页 1 bit0）→ DRV_FEAT 两页写 → FEATURES_OK 回读验。
fn vio_negotiate(regs: *mut u32) -> bool {
    vio_wr(regs, vio::mmio::STATUS, 0);
    let mut now = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
        return false;
    }
    let reset_deadline = now + VIO_RESET_CAP_NS;
    while vio_rd(regs, vio::mmio::STATUS) != 0 {
        if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 || now >= reset_deadline {
            return false;
        }
        if berry_thread_sleep(now + VIO_POLL_STEP_NS) != 0 {
            return false;
        }
    }
    vio_wr(regs, vio::mmio::STATUS, vio::ST_ACKNOWLEDGE | vio::ST_DRIVER);
    vio_wr(regs, vio::mmio::DEV_FEAT_SEL, 0);
    let f0 = vio_rd(regs, vio::mmio::DEV_FEAT);
    vio_wr(regs, vio::mmio::DEV_FEAT_SEL, 1);
    let f1 = vio_rd(regs, vio::mmio::DEV_FEAT);
    let Some([low, high]) = vio::gpu::scanout_features(f0, f1)
        .filter(|[low, _]| *low & vio::FEAT_INDIRECT_DESC != 0) else {
        eprintln!("guifbd: vgpu 特性缺席 f0={:#x} f1={:#x}", f0, f1);
        return false;
    };
    vio_wr(regs, vio::mmio::DRV_FEAT_SEL, 0);
    vio_wr(regs, vio::mmio::DRV_FEAT, low);
    vio_wr(regs, vio::mmio::DRV_FEAT_SEL, 1);
    vio_wr(regs, vio::mmio::DRV_FEAT, high);
    let want = vio::ST_ACKNOWLEDGE | vio::ST_DRIVER | vio::ST_FEATURES_OK;
    vio_wr(regs, vio::mmio::STATUS, want);
    if vio_rd(regs, vio::mmio::STATUS) != want {
        return false; // 设备撤 FEATURES_OK = 协商拒绝
    }
    true
}

/// DMA 几何（ring/buf 两页后备 PA——描述符地址直用）。
struct VioDma {
    vmo: Handle,
    lay: vio::RingLayout,
    buf_pa: u64,
}

/// 建控制队列（vblk `setup_queue` 直改：Q_SEL/Q_NUM/三址 LOW+HIGH/
/// Q_READY=1 回读验——modern 序）。
/// `seed` 是环页暂存里 `avail.idx` 与 `used.idx` 的起点：复位初始化播种零
/// （原样）；续用装载器留下的活设备时播种契约数（`vio::LIVE_CTRL_PUBLISHED`）
/// ——设备侧的消费游标停在那里，新环的序号必须与之衔接。整环页随后每发一条
/// 命令都整体落进 DMA，所以 used.idx 也是从这个暂存值出发的。
fn vio_setup_queue(regs: *mut u32, seed: u16) -> Option<VioDma> {
    let lay = vio::RingLayout::new(VIO_QSIZE as usize)?;
    {
        // SAFETY: 单线程独占窗（模块头 statics 注）；只动两个序号字段。
        let ring: &mut [u8; 4096] = unsafe { &mut *core::ptr::addr_of_mut!(VIO_RING) };
        vio::seed_live(ring, &lay, seed)?;
    }
    let mut vmo = 0 as Handle;
    if berry_vmo_create(VIO_DMA_LEN, 0, &mut vmo) != 0 || vmo == 0 {
        return None;
    }
    if berry_vmo_commit(vmo, 0, VIO_DMA_LEN) != 0 {
        return None;
    }
    let mut ring_pa = 0u64;
    let mut buf_pa = 0u64;
    if berry_vmo_get_phys(vmo, DMA_RING_OFF, &mut ring_pa) != 0
        || berry_vmo_get_phys(vmo, DMA_BUF_OFF, &mut buf_pa) != 0
    {
        return None;
    }
    vio_wr(regs, vio::mmio::Q_SEL, VIO_CTRLQ);
    if vio_rd(regs, vio::mmio::Q_NUM_MAX) < VIO_QSIZE as u32 {
        return None;
    }
    vio_wr(regs, vio::mmio::Q_NUM, VIO_QSIZE as u32);
    vio_wr(regs, vio::mmio::Q_READY, 0);
    for (lo, hi, pa) in [
        (vio::mmio::Q_DESC_LOW, vio::mmio::Q_DESC_HIGH, ring_pa),
        (vio::mmio::Q_AVAIL_LOW, vio::mmio::Q_AVAIL_HIGH, ring_pa + lay.avail_off as u64),
        (vio::mmio::Q_USED_LOW, vio::mmio::Q_USED_HIGH, ring_pa + lay.used_off as u64),
    ] {
        vio_wr(regs, lo, pa as u32);
        vio_wr(regs, hi, (pa >> 32) as u32);
    }
    vio_wr(regs, vio::mmio::Q_READY, 1);
    if vio_rd(regs, vio::mmio::Q_READY) != 1 {
        return None;
    }
    Some(VioDma { vmo, lay, buf_pa })
}

/// vgpu 后端实例（资源/队列/设备面就绪后的常驻句柄）。
struct Vgpu {
    regs: *mut u32,
    dma: VioDma,
    w: u32,
    h: u32,
    /// 本实例的资源号（命令里填的 `resource_id`）：复位初始化 1 号、续用 2 号。
    res: u32,
    /// 占用槽号与 `GET_DISPLAY_INFO` 的首 pmode（只记日志——`FB ok vgpu` 行用）。
    slot: usize,
    pmode: (u32, u32),
    /// 停刷位：一次提交通道失败即置——fb 窗同段 ramfb 扫描保屏活（坏设备
    /// 不得杀呈现链），后续提交短路。
    dead: bool,
    /// v2 异步面：已发布命令总数（自由运行 u16，与 used.idx 同口径环绕
    /// 对齐——reap 的期望值源）。init 四命令经 cmd_sync 逐条抬入。
    published: u16,
    /// 在途批命令数（0 = 闲——reap 短路；发车前必先收上一批 = DMA 缓冲
    /// 复用的正确性序）。
    pending: u16,
    /// 在途批 fence id（FLUSH 回执回显对拍锚——0 = 无在途）。
    pending_fence: u64,
    /// fence 单调源（1 起）。
    fence_seq: u64,
    /// v2 一次性串口观测位：per-rect 首批发车 / async 首次回收（证据面零
    /// 常态噪声——per-frame 打点会经 console 管道自激成环，立法禁入）。
    log_rects: bool,
    log_reap: bool,
    /// 续用序的收尾到期时刻（`CLOCK_MONOTONIC` 纳秒）：Some = 装载器那份资源还没撤。
    unref_at_ns: Option<u64>,
}

/// 等设备应答的失败面（[`Vgpu::wait_used`]）。
enum WaitFail {
    Clock,
    Read,
    Sleep,
    Timeout,
}

impl Vgpu {
    /// 等到 used.idx 追平 `expect`：先紧凑轮询 [`guifbd::WAIT_SPIN_NS`]，再一步一睡，
    /// 到帽放弃（判步单源 [`vio::wait_step`]）。`cmd_sync_capped` 与 `reap` 共用这一份
    /// ——发完命令就睡等于把处理器让给同优先级的其它服务，开机那一会儿让出去就要等
    /// 别人的时间片走完才排得回来。
    fn wait_used(&self, expect: u16, cap_ns: u64) -> Result<(), WaitFail> {
        let off = DMA_RING_OFF + self.dma.lay.used_off as u64 + 2;
        let mut now = 0u64;
        if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
            return Err(WaitFail::Clock);
        }
        let start = now;
        loop {
            let mut u = [0u8; 2];
            if berry_vmo_read(self.dma.vmo, u.as_mut_ptr(), off, 2) != 0 {
                return Err(WaitFail::Read);
            }
            if u16::from_le_bytes(u) == expect {
                return Ok(());
            }
            if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
                return Err(WaitFail::Clock);
            }
            match vio::wait_step(now.saturating_sub(start), cap_ns, guifbd::WAIT_SPIN_NS) {
                vio::WaitStep::Poll => continue,
                vio::WaitStep::Sleep => {
                    if berry_thread_sleep(now + guifbd::WAIT_SLEEP_STEP_NS) != 0 {
                        return Err(WaitFail::Sleep);
                    }
                }
                vio::WaitStep::GiveUp => return Err(WaitFail::Timeout),
            }
        }
    }
    /// 接管序第二段之前置：整幅 `TRANSFER_TO_HOST_2D`（同步单命令——接管是
    /// 一次性动作，走 cmd_sync 不走异步批：之后紧接的 SET_SCANOUT 也走
    /// cmd_sync，同一 ring 的 desc[0] 不许在异步批在途时改写）。契约 §8：
    /// 先传内容后切扫描源、不清屏。
    fn transfer_full_sync(&mut self) -> bool {
        let cmd: &mut [u8; 64] = unsafe { &mut *core::ptr::addr_of_mut!(VIO_CMD) };
        let Some(n) = vgp::encode_transfer_to_host_2d(
            cmd,
            &vgp::CtrlHdr::new(vgp::CMD_TRANSFER_TO_HOST_2D),
            &vgp::TransferToHost2d { r: vgp::Rect::new(0, 0, self.w, self.h), offset: 0, resource_id: self.res },
        ) else {
            return false;
        };
        matches!(self.cmd_sync(n), Some(vgp::Resp::OkNodata(_)))
    }

    /// 接管序第二段：`SET_SCANOUT`（资源已 TRANSFER 后才切扫描源——占位图
    /// 「Display output is not active.」到此消失）。
    fn set_scanout_sync(&mut self) -> bool {
        let cmd: &mut [u8; 64] = unsafe { &mut *core::ptr::addr_of_mut!(VIO_CMD) };
        let Some(n) = vgp::encode_set_scanout(
            cmd,
            &vgp::CtrlHdr::new(vgp::CMD_SET_SCANOUT),
            &vgp::SetScanout {
                r: vgp::Rect::new(0, 0, self.w, self.h),
                scanout_id: VIO_SCANOUT,
                resource_id: self.res,
            },
        ) else {
            return false;
        };
        matches!(self.cmd_sync(n), Some(vgp::Resp::OkNodata(_)))
    }

    /// 接管序第三段：整幅 `RESOURCE_FLUSH`（同步）——把已上传像素交
    /// `qemu_console_update`。
    fn flush_full_sync(&mut self) -> bool {
        let cmd: &mut [u8; 64] = unsafe { &mut *core::ptr::addr_of_mut!(VIO_CMD) };
        let Some(n) = vgp::encode_resource_flush(
            cmd,
            &vgp::CtrlHdr::new(vgp::CMD_RESOURCE_FLUSH),
            &vgp::ResourceFlush { r: vgp::Rect::new(0, 0, self.w, self.h), resource_id: self.res },
        ) else {
            return false;
        };
        matches!(self.cmd_sync(n), Some(vgp::Resp::OkNodata(_)))
    }

    /// 续用序收尾：撤掉装载器那份资源（1 号——扫描输出已切到本实例的 2 号，
    /// 它只是设备侧八兆字节的死图像）。由 [`Srv::unref_tick`] 在到期后调，调它
    /// 之前那一帧批已经收掉。尽力而为：撤不掉不碍显示，下次复位自清。
    fn unref_loader_resource(&mut self) -> bool {
        let cmd: &mut [u8; 64] = unsafe { &mut *core::ptr::addr_of_mut!(VIO_CMD) };
        let Some(n) = vgp::encode_resource_unref(
            cmd,
            &vgp::CtrlHdr::new(vgp::CMD_RESOURCE_UNREF),
            VIO_RES,
        ) else {
            return false;
        };
        matches!(self.cmd_sync(n), Some(vgp::Resp::OkNodata(_)))
    }

    /// 同步命令车（命令/响应对——QEMU 2D 全命令即答，used ring 收割即
    /// 背压）：调用方已把命令帧编进 VIO_CMD（长 cmd_len）→ 落 DMA → 间接
    /// 链 [cmd|resp] 构表落 DMA → ring desc[0] = INDIRECT 头 → 整 ring 页
    /// 落 DMA → dmb ish → 门铃 → poll used.idx 前进 → 读回响应（24B 头
    /// 分流，DISPLAY_INFO 补整帧）。任一面失败 None（调用方定死法）。
    fn cmd_sync(&mut self, cmd_len: usize) -> Option<vgp::Resp> {
        self.cmd_sync_capped(cmd_len, VIO_POLL_CAP_NS)
    }

    /// 同 [`Vgpu::cmd_sync`]，等应答的帽由调用方给（续用序的验通命令用短帽——
    /// 续不上要尽快退回复位初始化，不在 10 秒帽里干等）。
    fn cmd_sync_capped(&mut self, cmd_len: usize, cap_ns: u64) -> Option<vgp::Resp> {
        // SAFETY: 单线程独占窗（模块头 statics 注）。
        let ring: &mut [u8; 4096] = unsafe { &mut *core::ptr::addr_of_mut!(VIO_RING) };
        let ind: &mut [u8; CHAIN_MAX * vio::DESC_SZ] =
            unsafe { &mut *core::ptr::addr_of_mut!(VIO_IND) };
        let cmd: &[u8; 64] = unsafe { &*core::ptr::addr_of!(VIO_CMD) };
        let ents = [
            ChainEnt { addr: self.dma.buf_pa + CMD_OFF, len: cmd_len as u32, write: false },
            ChainEnt { addr: self.dma.buf_pa + RESP_OFF, len: RESP_CAP as u32, write: true },
        ];
        let n_ind = chain_put(ind, &ents)?;
        if berry_vmo_write(self.dma.vmo, cmd.as_ptr(), DMA_BUF_OFF + CMD_OFF, cmd_len) != 0
            || berry_vmo_write(self.dma.vmo, ind.as_ptr(), DMA_BUF_OFF + IND_OFF, n_ind) != 0
        {
            return None;
        }
        vio::put_desc(
            ring,
            &self.dma.lay,
            0,
            self.dma.buf_pa + IND_OFF,
            n_ind as u32,
            vio::DESC_F_INDIRECT,
            0,
        )?;
        let expect = {
            let old = vio::get_u16(ring, self.dma.lay.avail_off + 2)?;
            vio::publish(ring, &self.dma.lay, 0)?;
            old.wrapping_add(1)
        };
        // v2 记账：单命令发布入总数（reap 的 used.idx 对齐期望——cmd_sync
        // 自身仍同步等完，pending 恒不加）。
        self.published = self.published.wrapping_add(1);
        if berry_vmo_write(self.dma.vmo, ring.as_ptr(), DMA_RING_OFF, 4096) != 0 {
            return None;
        }
        #[cfg(target_arch = "aarch64")] // SAFETY: Normal 写 → ARM MMIO 门铃，x86 不授此窗。
        unsafe { core::arch::asm!("dmb ish") };
        vio_wr(self.regs, vio::mmio::Q_NOTIFY, VIO_CTRLQ);
        // 等应答：先紧凑轮询再一步一睡（`wait_used`）；帽由调用方给。
        self.wait_used(expect, cap_ns).ok()?;
        // 整洁面：中断状态确认（poll 模型 ACK 清之——vblk 同款）。
        let isr = vio_rd(self.regs, vio::mmio::INT_STATUS);
        if isr != 0 {
            vio_wr(self.regs, vio::mmio::INT_ACK, isr);
        }
        // 读回响应：24B 头分流（DISPLAY_INFO 补整帧；NODATA/错误族恰 24B）。
        let resp: &mut [u8; RESP_CAP] = unsafe { &mut *core::ptr::addr_of_mut!(VIO_RESP) };
        if berry_vmo_read(self.dma.vmo, resp.as_mut_ptr(), DMA_BUF_OFF + RESP_OFF, 24) != 0 {
            return None;
        }
        let kind = u32::from_le_bytes(resp[0..4].try_into().ok()?);
        let full = if kind == vgp::RESP_OK_DISPLAY_INFO { RESP_CAP } else { 24 };
        if berry_vmo_read(self.dma.vmo, resp.as_mut_ptr(), DMA_BUF_OFF + RESP_OFF, full) != 0 {
            return None;
        }
        vgp::parse_resp(&resp[..full])
    }

    /// v2 停刷出口（通道死——单行诊断 + dead；fb 窗同段 ramfb 扫描保屏活，
    /// 服务不死，v1 `dead` 语义延承）。返回 false 供发车路径短路。
    fn die(&mut self, why: &str) -> bool {
        self.dead = true;
        self.pending = 0; // 停刷后不再回收（缓冲不再复用）
        eprintln!("guifbd: vgpu 提交通道停刷（{}）", why);
        false
    }

    /// v2 回收（发车/回执拆分的回执半——「响应桶延迟消费」）：等 used.idx
    /// 追平 published（先紧凑轮询再一步一睡，10 秒帽；v1 cmd_sync 同一份 `wait_used`）→ 中断 ACK →
    /// 响应桶单次读回（pending×24B）→ 逐命令 OK + 末命令（FLUSH）fence
    /// 回显校验。QEMU 2D 控制队列 BH 单轮吃全批（`virtio_gpu_handle_ctrl`
    /// while-pop），发车到回执 = 一个 BH 往返——**正常态下帧间 CPU 工作
    /// （blit/编帧/应答）已把等待摊薄到零**（12 号 §4.3 爆点的拆法）。
    /// fence 机制定谳：QEMU 2D 即答路径不挂起（fence 位只回显 fence_id 进
    /// 回执——`virtio_gpu_ctrl_response`），即发即收、无第二时间轴。
    fn reap(&mut self) -> bool {
        if self.pending == 0 {
            return true; // 闲态短路（init 后首帧/停刷后）
        }
        let t0 = now_ns();
        if let Err(e) = self.wait_used(self.published, VIO_POLL_CAP_NS) {
            return self.die(match e {
                WaitFail::Timeout => "v2 reap 超时",
                WaitFail::Read => "v2 used 读回",
                WaitFail::Sleep => "v2 reap sleep",
                WaitFail::Clock => "v2 clock",
            });
        }
        // 整洁面：中断状态确认（poll 模型 ACK 清之——vblk/v1 同款；批单次）。
        let isr = vio_rd(self.regs, vio::mmio::INT_STATUS);
        if isr != 0 {
            vio_wr(self.regs, vio::mmio::INT_ACK, isr);
        }
        // 响应桶延迟消费：单次读回 + 逐命令校验（错误族/缺 fence 回显 → 停刷）。
        let n = self.pending as usize;
        // SAFETY: 单线程独占窗（模块头 statics 注）。
        let resp: &mut [u8; FRAME_CMD_MAX * vgp::RESP_OK_NODATA_SZ] =
            unsafe { &mut *core::ptr::addr_of_mut!(VIO_ARESP) };
        if berry_vmo_read(
            self.dma.vmo,
            resp.as_mut_ptr(),
            DMA_BUF_OFF + ARESP_OFF,
            n * vgp::RESP_OK_NODATA_SZ,
        ) != 0
        {
            return self.die("v2 回执桶读回");
        }
        if !batch_resps_ok(&resp[..], n, self.pending_fence) {
            return self.die("v2 回执校验");
        }
        // 一次性观测行：async 首次回收的实等时长（爆点拆除效果的直接读数
        // ——正常态 ≈0：设备在帧间已完成）。
        if !self.log_reap {
            self.log_reap = true;
            let wait = now_ns().wrapping_sub(t0);
            println!("VGPU2 reap ns={} k={}", wait, n);
        }
        self.pending = 0;
        true
    }

    /// v2 帧提交（per-rect + 异步发车——12 号 §4.3 模型）：
    ///
    /// - **矩形集**：full → 单全帧矩形（v1 等形回退路径——SUBMIT FULL/
    ///   console/init 首推共用；console 路 Fbcon 光标私有零脏区上报，v2
    ///   保持全帧形但获异步化收益——真 console per-rect 挂 v3，前置 =
    ///   berry-fbcon 脏区面）；K>0 → K×TRANSFER（逐矩形，offset =
    ///   y×stride+x×4）+ 1×FLUSH（包络——协议 FLUSH 单矩形无 N-rect 数组
    ///   形，Linux `virtgpu_plane.c` 包络同构；合并挂 v3）。
    /// - **发车不等回执**：编帧（statics）→ 回收上帧 → 构链落 DMA →
    ///   publish 全批 → **单次门铃** → 返回。CPU 编帧与设备处理上帧重叠
    ///   （2-deep：上一帧回执在本帧发车前收——爆点拆出单帧外）。
    /// - **背压定谳（如实注）**：单帧在途 ≤ FRAME_CMD_MAX=9 ≤ qsize=16，
    ///   发车前必先 reap——virtqueue 满**结构不可达**，无需同步退化档；
    ///   更深流水线（多帧在途+缓冲池+信用记账）挂 v3。
    /// - 全矩形界外（裁剪空集）= blit 零写入 → 零提交（「无 damage 不
    ///   提交」的设备侧同构执法）。
    fn submit_frame(&mut self, full: bool, rects: &[gp::Rect], rect_count: usize) -> usize {
        // 返回值 = 上传的 TRANSFER 矩形数（2026-11-27 起给提交路径诊断行用；
        // dead/空集/停刷路恒 0）。
        if self.dead {
            return 0;
        }
        // ① gp→vgp 矩形换面（full = 单全帧矩形）。
        let mut vr = [vgp::Rect::new(0, 0, 0, 0); FLUSH_RECT_MAX];
        let n_src = if full {
            vr[0] = vgp::Rect::new(0, 0, self.w, self.h);
            1
        } else {
            let k = rect_count.min(FLUSH_RECT_MAX);
            for i in 0..k {
                vr[i] = vgp::Rect::new(rects[i].x, rects[i].y, rects[i].w, rects[i].h);
            }
            k
        };
        // ② 裁剪 + 包络（guest blit 路同构交域语义）。
        let mut cl = [vgp::Rect::new(0, 0, 0, 0); FLUSH_RECT_MAX];
        let Some((kept, env)) = rects_clip_into(&mut cl, &vr[..n_src], self.w, self.h) else {
            self.die("v2 裁剪超容"); // 理论不可达（wire 帽 ≤ DAMAGE_MAX 互钉）
            return 0;
        };
        if kept == 0 {
            return 0; // 全界外：blit 零写入——无 damage 不提交
        }
        // ③ 编帧批（statics——与设备处理上帧重叠）。
        let fence = self.fence_seq.wrapping_add(1);
        // SAFETY: 单线程独占窗（模块头 statics 注）。
        let cmds: &mut [u8; FRAME_CMD_MAX * ACMD_SZ] =
            unsafe { &mut *core::ptr::addr_of_mut!(VIO_ACMD) };
        let Some(n) = frame_flush_batch(cmds, self.res, self.w, self.h, &cl[..kept], &env, fence)
        else {
            self.die("v2 批编帧");
            return 0;
        };
        // ④ 回收上帧回执（发车前——DMA 缓冲复用的正确性序）。
        if !self.reap() {
            return 0;
        }
        // ⑤ 构链：每命令间接链 [cmd_i | resp_i]（resp 24B 设备写槽 = 桶位）。
        let ind: &mut [u8; FRAME_CMD_MAX * 2 * vio::DESC_SZ] =
            unsafe { &mut *core::ptr::addr_of_mut!(VIO_AIND) };
        for i in 0..n {
            // 槽 i < n-1 = TRANSFER（56B）；末槽 = FLUSH（48B）。
            let cmd_len = if i + 1 < n {
                vgp::CMD_TRANSFER_TO_HOST_2D_SZ
            } else {
                vgp::CMD_RESOURCE_FLUSH_SZ
            };
            let ents = [
                ChainEnt {
                    addr: self.dma.buf_pa + ACMD_OFF + (i as u64) * ACMD_SZ as u64,
                    len: cmd_len as u32,
                    write: false,
                },
                ChainEnt {
                    addr: self.dma.buf_pa + ARESP_OFF + (i as u64) * vgp::RESP_OK_NODATA_SZ as u64,
                    len: vgp::RESP_OK_NODATA_SZ as u32,
                    write: true,
                },
            ];
            if chain_put(&mut ind[i * 2 * vio::DESC_SZ..(i + 1) * 2 * vio::DESC_SZ], &ents)
                .is_none()
            {
                self.die("v2 构链");
                return 0;
            }
        }
        // ⑥ 落 DMA（两写——v1 每命令三写 × n 命令 → 批恒两写）。
        if berry_vmo_write(
            self.dma.vmo,
            cmds.as_ptr(),
            DMA_BUF_OFF + ACMD_OFF,
            n * ACMD_SZ,
        ) != 0
            || berry_vmo_write(
                self.dma.vmo,
                ind.as_ptr(),
                DMA_BUF_OFF + AIND_OFF,
                n * 2 * vio::DESC_SZ,
            ) != 0
        {
            self.die("v2 DMA 写");
            return 0;
        }
        // ⑦ ring：desc[i] = INDIRECT 头（指本命令表）→ publish 全批 → 整
        // ring 页单写 → dmb → **单次门铃**（QEMU ctrl BH 一轮吃全批）。
        let ring: &mut [u8; 4096] = unsafe { &mut *core::ptr::addr_of_mut!(VIO_RING) };
        for i in 0..n {
            if vio::put_desc(
                ring,
                &self.dma.lay,
                i,
                self.dma.buf_pa + AIND_OFF + (i as u64) * (2 * vio::DESC_SZ) as u64,
                (2 * vio::DESC_SZ) as u32,
                vio::DESC_F_INDIRECT,
                0,
            )
            .is_none()
                || vio::publish(ring, &self.dma.lay, i as u16).is_none()
            {
                self.die("v2 ring 构表");
                return 0;
            }
        }
        self.published = self.published.wrapping_add(n as u16);
        if berry_vmo_write(self.dma.vmo, ring.as_ptr(), DMA_RING_OFF, 4096) != 0 {
            self.die("v2 ring 写");
            return 0;
        }
        #[cfg(target_arch = "aarch64")] // SAFETY: Normal 写 → ARM MMIO 门铃，x86 不授此窗。
        unsafe { core::arch::asm!("dmb ish") };
        vio_wr(self.regs, vio::mmio::Q_NOTIFY, VIO_CTRLQ);
        self.pending = n as u16;
        self.pending_fence = fence;
        self.fence_seq = fence;
        // 一次性观测行：per-rect 首用（K + 包络脏区率 r‰——12 号 §4 r 模型
        // 的串口读数源；per-frame 打点自激成环，立法一次性）。
        if !full && !self.log_rects {
            self.log_rects = true;
            let env_area = env.width as u64 * env.height as u64;
            let full_area = self.w as u64 * self.h as u64;
            let permille = env_area * 1000 / full_area.max(1);
            println!(
                "VGPU2 rect k={} env={}x{}+{}+{} r={}\u{2030}",
                kept, env.width, env.height, env.x, env.y, permille
            );
        }
        kept
    }

    /// v2 全帧形入口（console 路 / init 首推 / SUBMIT FULL——v1 `flush_full`
    /// 的异步化等形）。
    fn submit_full(&mut self) {
        self.submit_frame(true, &[], 0);
    }
}

/// 初始化链入口：先试续用装载器留下的活设备（[`vio_adopt`]，屏上不闪），续不
/// 上再走复位初始化（[`vio_init_reset`]）。`adopt` 为假直接复位初始化——监督
/// 重启的显示服务（队列早被上一个实例用走）。每步失败单行诊断 + None（调用方
/// 落 ramfb 保活；gpu 相 `FB ok vgpu` 缺席 = smoke FAIL loud）。
fn vio_init(w: usize, h: usize, stride: usize, fmt_raw: u32, fb_pa: u64, adopt: bool) -> Option<Vgpu> {
    if adopt {
        if let Some(v) = vio_adopt(w, h, stride, fmt_raw, fb_pa) {
            return Some(v);
        }
    }
    vio_init_reset(w, h, stride, fmt_raw, fb_pa)
}

/// 续用装载器留下的活设备（开机双模式契约 §8 补刀；两头靠 `berry-virtio` 的
/// [`vio::ST_LIVE`] 与 [`vio::LIVE_CTRL_PUBLISHED`] 对上）。
///
/// 规范的初始化序从复位起，而复位会把扫描输出拆掉——屏上立刻换成 QEMU 的
/// `Display output is not active.` 占位图，到本服务重新挂上扫描源才换回来
/// （2026-11-30 迹点实测 117 毫秒，其中约 110 毫秒是旧等法睡了一步之后醒来
/// 排不上处理器——那时最高优先级上有内核的 `waker` 在忙转）。装载器离开时设备
/// 是活的：四位置满、扫描输出指着它的 1 号资源、
/// 控制队列恰好发布了契约那么多条命令。这里就不复位、不重协商：
///
/// 1. 状态恰为 [`vio::ST_LIVE`] 才试（`guifbd::device_left_live`）；
/// 2. 控制队列换到自己的环上，序号从契约数续起（`vio_setup_queue`）；
/// 3. 第一条命令 `GET_DISPLAY_INFO` 带短帽验通——验的就是「设备侧游标确实
///    停在装载器停下的地方、`INDIRECT_DESC` 确实协商过」：显示服务被监督
///    重启时队列早被上一个实例用走，这条命令发不出去，帽到即退；
/// 4. 另建 2 号资源挂同一块缓冲。1 号还在扫描输出上，屏上内容不变，等
///    调用方定好首帧、整幅上传之后才切过去（[`vio_takeover`]）。
///
/// 任一步不成 → 单行诊断 + None，调用方走复位初始化（那一路屏上会闪一次
/// 占位图，功能照常）。几何门的诊断归复位路打，这里静默返回。
fn vio_adopt(w: usize, h: usize, stride: usize, fmt_raw: u32, fb_pa: u64) -> Option<Vgpu> {
    let declined = |why: &str| -> Option<Vgpu> {
        eprintln!("guifbd: vgpu live adopt declined why={}", why);
        None
    };
    if stride != w * 4 || vgp::ramfb_fmt_to_gpu(fmt_raw).is_none() {
        return None;
    }
    let slot = vio_scan()?;
    let regs = vio_regs(slot);
    if !guifbd::device_left_live(vio_rd(regs, vio::mmio::STATUS)) {
        return None; // 不是装载器离开时的样子——复位路照常，不算降级
    }
    let Some(dma) = vio_setup_queue(regs, vio::LIVE_CTRL_PUBLISHED) else {
        return declined("queue");
    };
    let mut v = Vgpu {
        regs,
        dma,
        w: w as u32,
        h: h as u32,
        res: VIO_RES_ADOPT,
        slot,
        pmode: (0, 0),
        dead: false,
        published: vio::LIVE_CTRL_PUBLISHED,
        pending: 0,
        pending_fence: 0,
        fence_seq: 0,
        log_rects: false,
        log_reap: false,
        unref_at_ns: None,
    };
    // 验通：GET_DISPLAY_INFO 带短帽。
    let cmd: &mut [u8; 64] = unsafe { &mut *core::ptr::addr_of_mut!(VIO_CMD) };
    let n = vgp::encode_get_display_info(cmd, &vgp::CtrlHdr::new(vgp::CMD_GET_DISPLAY_INFO))?;
    match v.cmd_sync_capped(n, VIO_ADOPT_CAP_NS) {
        Some(vgp::Resp::OkDisplayInfo(_, info)) => v.pmode = (info.pmodes[0].r.width, info.pmodes[0].r.height),
        _ => return declined("probe"),
    }
    // 另建 2 号资源（1 号是装载器那份，还在扫描输出上）。
    let n = vgp::encode_resource_create_2d(
        cmd,
        &vgp::CtrlHdr::new(vgp::CMD_RESOURCE_CREATE_2D),
        &vgp::Create2d {
            resource_id: VIO_RES_ADOPT,
            format: vgp::ramfb_fmt_to_gpu(fmt_raw)?,
            width: w as u32,
            height: h as u32,
        },
    )?;
    if !matches!(v.cmd_sync(n), Some(vgp::Resp::OkNodata(_))) {
        return declined("create");
    }
    let Some((addr, len)) = attach_entry(fb_pa, (stride * h) as u64) else {
        return declined("backing-range");
    };
    let n = vgp::encode_resource_attach_backing(
        cmd,
        &vgp::CtrlHdr::new(vgp::CMD_RESOURCE_ATTACH_BACKING),
        VIO_RES_ADOPT,
        &[vgp::MemEntry { addr, length: len }],
    )?;
    if !matches!(v.cmd_sync(n), Some(vgp::Resp::OkNodata(_))) {
        return declined("backing");
    }
    println!("guifbd: vgpu live adopt idx={}", vio::LIVE_CTRL_PUBLISHED);
    Some(v)
}

/// 初始化链第一段（lib `INIT_SEQ` 前三命令——GET_DISPLAY_INFO → CREATE_2D →
/// ATTACH_BACKING：建资源加挂 backing）。**SET_SCANOUT 不在这里**（开机双模式
/// 契约 §8 接管序：先定首帧内容、TRANSFER 整幅，再切扫描输出——第二、三段
/// 在 [`vio_takeover`]）。每步失败单行诊断 + None（调用方落 ramfb 保活；gpu
/// 相 `FB ok vgpu` 缺席 = smoke FAIL loud）。
/// 复位初始化（规范序；[`vio_adopt`] 续不上、监督重启的显示服务、旧装载器都
/// 走这里——屏上会闪一次占位图）。
fn vio_init_reset(w: usize, h: usize, stride: usize, fmt_raw: u32, fb_pa: u64) -> Option<Vgpu> {
    let Some(slot) = vio_scan() else {
        return None; // 无设备静默（ramfb 红线）；异常面 vio_scan 自打诊断
    };
    // 几何门两道（**scan 后**——无设备相零输出红线的构造保证）：v1 packed
    // stride（QEMU 侧资源 pixman stride = w×4，非 packed 几何挂 v2）+ BGRX
    // 直配单档（ramfb fmt=1 同字节序零转换）。
    if stride != w * 4 {
        eprintln!("guifbd: vgpu stride={} 非 packed（v1 只支持 w×4）", stride);
        return None;
    }
    let Some(gpu_fmt) = vgp::ramfb_fmt_to_gpu(fmt_raw) else {
        eprintln!("guifbd: vgpu fmt={} 非 BGRX 直配档", fmt_raw);
        return None;
    };
    let regs = vio_regs(slot);
    if !vio_negotiate(regs) {
        eprintln!("guifbd: vgpu init fail: 协商（VERSION_1+INDIRECT）");
        return None;
    }
    let Some(dma) = vio_setup_queue(regs, 0) else {
        eprintln!("guifbd: vgpu init fail: 控制队列建制");
        return None;
    };
    // 规范序：队列建制后 DRIVER_OK（此后设备可消费 avail——vblk 同位）。
    vio_wr(
        regs,
        vio::mmio::STATUS,
        vio::ST_ACKNOWLEDGE | vio::ST_DRIVER | vio::ST_FEATURES_OK | vio::ST_DRIVER_OK,
    );
    let mut v = Vgpu {
        regs,
        dma,
        w: w as u32,
        h: h as u32,
        res: VIO_RES,
        slot,
        pmode: (0, 0),
        dead: false,
        published: 0,
        pending: 0,
        pending_fence: 0,
        fence_seq: 0,
        log_rects: false,
        log_reap: false,
        unref_at_ns: None,
    };
    let cmd: &mut [u8; 64] = unsafe { &mut *core::ptr::addr_of_mut!(VIO_CMD) };
    // ① GET_DISPLAY_INFO（带载荷响应——传输往返首验；pmode[0] 只记日志
    // 不执法：v1 几何随 fbinfo（GOP 基线同款），分辨率动态面挂 v2）。
    let n = vgp::encode_get_display_info(cmd, &vgp::CtrlHdr::new(vgp::CMD_GET_DISPLAY_INFO))?;
    let (pw, ph) = match v.cmd_sync(n) {
        Some(vgp::Resp::OkDisplayInfo(_, info)) => {
            (info.pmodes[0].r.width, info.pmodes[0].r.height)
        }
        _ => {
            eprintln!("guifbd: vgpu init fail: GET_DISPLAY_INFO");
            return None;
        }
    };
    v.pmode = (pw, ph);
    // ② RESOURCE_CREATE_2D（scanout 尺寸 BGRX）。
    let n = vgp::encode_resource_create_2d(
        cmd,
        &vgp::CtrlHdr::new(vgp::CMD_RESOURCE_CREATE_2D),
        &vgp::Create2d { resource_id: VIO_RES, format: gpu_fmt, width: w as u32, height: h as u32 },
    )?;
    if !matches!(v.cmd_sync(n), Some(vgp::Resp::OkNodata(_))) {
        eprintln!("guifbd: vgpu init fail: RESOURCE_CREATE_2D");
        return None;
    }
    // ③ ATTACH_BACKING（fb 窗连续物理段单 entry——lib `attach_entry` 段
    // 切面；per-page 表挂 v2 动态分辨率刀）。
    let Some((addr, len)) = attach_entry(fb_pa, (stride * h) as u64) else {
        eprintln!("guifbd: vgpu init fail: backing 段切");
        return None;
    };
    let n = vgp::encode_resource_attach_backing(
        cmd,
        &vgp::CtrlHdr::new(vgp::CMD_RESOURCE_ATTACH_BACKING),
        VIO_RES,
        &[vgp::MemEntry { addr, length: len }],
    )?;
    if !matches!(v.cmd_sync(n), Some(vgp::Resp::OkNodata(_))) {
        eprintln!("guifbd: vgpu init fail: ATTACH_BACKING");
        return None;
    }
    Some(v)
}

/// 接管序第二、三段（开机双模式契约 §8；两种模式共用——调用方已在第一段
/// 之后把首帧内容定进缓冲：splash 形是 BerryBoot 第 0 帧或 guifbd 自合成的
/// 第 0 帧，verbose 形是装载器日志加环回放的首屏）：TRANSFER 整幅 →
/// SET_SCANOUT → RESOURCE_FLUSH。今天的序是 vio_init 里就 SET_SCANOUT、首个
/// TRANSFER 在其后——BerryBoot 的第 0 帧被清掉、切换瞬间还有一帧没内容；
/// 改成先传内容后切扫描源。任一段失败 → false（调用方落 ramfb 保活）。
fn vio_takeover(v: &mut Vgpu) -> bool {
    if !v.transfer_full_sync() {
        eprintln!("guifbd: vgpu init fail: TRANSFER_TO_HOST_2D");
        return false;
    }
    // ④ SET_SCANOUT（r ≥16×16——QEMU `virtio_gpu_do_set_scanout` 执法）。
    if !v.set_scanout_sync() {
        eprintln!("guifbd: vgpu init fail: SET_SCANOUT");
        return false;
    }
    if !v.flush_full_sync() {
        eprintln!("guifbd: vgpu init fail: RESOURCE_FLUSH");
        return false;
    }
    // 续用序收尾不在这里做：扫描输出已切到本实例的资源，装载器那份可以撤了，但资源注销
    // 在设备侧要一毫秒上下、尾部更长——放在这里同步等，等不住就得让出处理器，一让
    // 就是别人的一个时间片（实测一靴在这里空等 197 毫秒）。记下到期时刻，由
    // [`Srv::unref_tick`] 在接管完成一秒后撤：先把在途的那一帧批收掉再发这条命令
    // （撤不掉不碍显示）。
    v.unref_at_ns = if v.res == VIO_RES_ADOPT { Some(now_ns() + UNREF_DELAY_NS) } else { None };
    println!("FB ok vgpu slot={} pmode={}x{}", v.slot, v.pmode.0, v.pmode.1);
    true
}

pub(crate) fn main() {
    // —— B1-b+c：boot 交接（模块头注①）——svcmgr 预拉本服务后把 virtio
    // 窗映进本空间 VIRTIO_MMIO_VA，经 stdin 通道发 'w'/'n' 单字节。**首
    // syscall = 读该字节**：窗未映先碰 = D-abort 杀服务，读字节是序保证
    // 非数据面。旧 svcmgr（feeder EOF）/交接破缺 → None → Ramfb（缺省
    // 安全：交接面任何破绽落现役行为，版本混布防御）。
    let backend = {
        let mut b = [0u8; 1];
        // SAFETY: libc read 桩（fd 0 → stdin 通道 recv，阻塞 10s 帽内置
        // ——bsh readline 同链）；1 字节读无越界面。
        let n = read(0, b.as_mut_ptr() as *mut core::ffi::c_void, 1);
        backend_from_handoff(if n == 1 && cfg!(target_arch = "aarch64") { Some(b[0]) } else { None })
    };
    // Runtime GUI policy is supplied by the kernel's TierReceipt projection.
    // Read it before touching the framebuffer or probing the GPU so S0/E0
    // products never run a GUI service.
    let tier = match read_tier_projection(self_proc_h()) {
        Some(p) => p,
        None => {
            eprintln!("guifbd: tier receipt unavailable; park");
            berry_libc::park();
        }
    };
    println!(
        "eco: tier policy applied cpu={} mem={} gpu={} effects={} refresh={} fps={} freeze={} deep_idle={}",
        tier.receipt.cpu_tier,
        tier.receipt.mem_tier,
        tier.receipt.gpu_tier,
        tier.receipt.effects_tier,
        tier.max_refresh_hz,
        tier.target_fps_cap,
        tier.freeze_bg_strict as u8,
        tier.sched_deep_idle as u8
    );
    let Some((gfx, tier)) = tier.for_gfx() else {
        eprintln!("guifbd: no-screen tier; park");
        berry_libc::park();
    };
    // 几何 info VMO（boot 72B 九域 u64 LE：fb_pa/w/h/stride/fmt/gui/
    // refresh_hz + 软面板 cfg 两域——第 8/9 域 = 刀2 尾插；refresh 刀2
    // 尾插域经薄壳交接面透传，ours 48B 六域旧注由本注取代）。
    let h: Handle = gift2_h();
    if h == 0 {
        // svcmgr 探测门后恒随行 info——理论不可达；eprintln loud 兜底。
        eprintln!("guifbd: no fbinfo gift");
        berry_libc::park();
    }
    // 几何 info VMO：一页 4096 字节（开机双模式契约 §5：域 1 到 5 现役
    // fb_pa/w/h/stride/fmt、第 6 域三态 gui、第 7 域率、第 8/9 域软面板 cfg、
    // 第 10 到 14 域开机面旗与真值、页内 512 起装载器日志）。读长从 72 改成
    // 4096；旧 svcmgr 的监督重启路只给 72 字节快照 → 读 4096 失败退读 72
    // （缺域读零 = 旧内核形，一切退成今天的行为）。页放堆上（栈只 48 KiB）。
    let mut page: Vec<u8> = Vec::new();
    if page.try_reserve_exact(4096).is_err() {
        eprintln!("guifbd: fbinfo page alloc fail");
        berry_libc::park();
    }
    page.resize(4096, 0);
    let page_len = {
        let mut got = 4096usize;
        if berry_vmo_read(h, page.as_mut_ptr(), 0, 4096) != 0 {
            page.fill(0);
            if berry_vmo_read(h, page.as_mut_ptr(), 0, 72) != 0 {
                eprintln!("guifbd: fbinfo read failed");
                berry_libc::park();
            }
            got = 72;
        }
        got
    };
    page.truncate(page_len);
    let info = FbInfo::parse(&page);
    let (fb_pa, w, h, stride) = (info.fb_pa as usize, info.w as usize, info.h as usize, info.stride as usize);
    let fmt_raw = info.fmt;
    // 第 6 域 = GUI 模式（兼容读法：非零即 GUI——旧内核布尔、新内核三态同
    // 走 `gui_mode != 0`；新代码读第 10 域在 `info.face`）。
    let gui = info.gui();
    // 第 7 域 = 刷新率（旧内核 48B → 零页域读 0；语义层校验/回退在
    // `boot_panel_tier`——0 与表外值同路 loud 回退 60，规范 §4-1/§4-2）。
    let boot_hz = info.hz;
    // 第 8/9 域 = 软面板 cfg（旧内核 56B → 零页域读 0 = 缺省 Tiered/
    // FREE/无故障——add-only 尾插兼容读；位布局单源 guiproto
    // `softpanel::PanelCfg::from_domains`，kernel 打包手镜像对拍钉板）。
    let panel_cfg = gp::softpanel::PanelCfg::from_domains(info.panel_d7, info.panel_d8);
    if panel_cfg != gp::softpanel::PanelCfg::DEFAULT {
        // 非缺省旋钮到位的证据行（宿主探针取证面；kernel 侧另有
        // `PANEL cfg` 前导行）。
        eprintln!(
            "guifbd: panel cfg model={} mode={} seed={} drop={} jit={} sw={}",
            panel_cfg.model,
            panel_cfg.mode,
            panel_cfg.seed,
            panel_cfg.drop_permille,
            panel_cfg.jitter_ns,
            panel_cfg.sw_drop
        );
    }
    // QEMU ramfb fmt=1 = DRM_FORMAT_XRGB8888（LE 内存 B,G,R,X）。本仓
    // `PixelFormat::Rgbx.pack` 才落该字节序；历史 `Bgrx` 映射把 R/B 互换，
    // 桌面蓝灰显示成土棕（截图实证）。只改显示契约映射。
    let fmt = match fmt_raw {
        1 => PixelFormat::Rgbx,
        0 => PixelFormat::Bgrx,
        _ => {
            eprintln!("guifbd: unsupported fmt={}", fmt_raw);
            berry_libc::park();
        }
    };
    // 行弹舱启动门：几何非 ramfb 基线（stride 越帽）= blit 弹舱越界风险，
    // 宁可不起服务（FAIL loud）不留未定义行为面。
    if stride > ROW_BOUNCE_MAX {
        eprintln!("guifbd: stride {} over bounce cap", stride);
        berry_libc::park();
    }
    // fb 窗借用（映射幅 = ceil_page(stride*h) ≥ 本幅——boot 双页对齐执法）。
    // SAFETY: mmio_vmo 映射在 spawn 期由 berry-exec 落位 FB_VA；几何来自
    // boot info VMO（与映射幅同源构造），界内必然已映射。
    let fb: &mut [u8] =
        unsafe { core::slice::from_raw_parts_mut(FB_VA as *mut u8, stride * h) };
    // 仅诊断镜像：在 FBW 清屏前用独立光标向实际映射写入拆包汉字。
    #[cfg(feature = "frame-probe")]
    if info.wants_fbw() {
        let fg = (255, 255, 255);
        let bg = (0, 0, 0);
        {
            let mut probe = guifbd::console(fb, w, h, stride, fmt).expect("console geometry");
            assert!(probe.cols() >= 2, "CJK probe requires two columns");
            let mut text = guifbd::ConsoleText::default();
            for byte in "中".bytes() {
                text.write(&mut probe, &[byte], fg, bg);
            }
        }
        let glyph = confont::wide('中' as u32).expect("console CJK coverage");
        for y in 0..16 {
            for x in 0..16 {
                let v = if glyph[y * 2 + x / 8] & (0x80 >> (x % 8)) != 0 { 255 } else { 0 };
                assert_eq!(px(stride, x, y), fmt.pack(v, v, v), "CJK pixel {x},{y}");
            }
        }
        println!("FB UTF8 split ok");
    }
    let mut con = match guifbd::console(fb, w, h, stride, fmt) {
        Some(c) => c,
        None => {
            eprintln!("guifbd: fbcon geometry rejected");
            berry_libc::park();
        }
    };

    // —— 批B：带缓存 boot 一次性堆分配（SPEC §3——**绝不能入 Srv/栈**：
    // guifbd 栈只 48KiB〔svcmgr stack_pages:12〕bounce 已占 16KiB。Box::leak
    // 常驻段先例 launcher main.rs；超门或分配失败 → 带面禁用 loud，
    // 裁剪与现网行为不变〔仅无缓存/重放〕）。门 = 堆 − 保留额，留给 fbinfo 页
    // 与开机面（verbose 文字面约 128 KiB——门等于整堆时 1920 宽分完只剩 12,240 B，
    // 文字面起不来；lib `BAND_CACHE_RESERVE`）。分配次序写死（契约 §0）：带缓存
    // 先、开机面状态体后——开机面的首帧内容要在接管 TRANSFER 之前定进缓冲，
    // 所以带缓存提到 FBW/vio_init 之前分配（它只依赖帧宽）。——
    // Non-GUI serial mirroring needs a RAM shadow for wide-cell editing.
    // Prefer that screen over optional band caches on unusually tall displays.
    let vt_bytes = (w / 8).saturating_mul(h / 16).saturating_mul(core::mem::size_of::<berry_confont::vt::Cell>());
    let band_cache: Option<&'static mut [u32]> = match band_cache_bytes(w as u32) {
        Some(bytes) if !gui && bytes.saturating_add(vt_bytes).saturating_add(32 << 10)
            > guifbd::BAND_CACHE_HEAP => None,
        Some(bytes) => {
            let mut v: Vec<u32> = Vec::new();
            match v.try_reserve_exact(bytes / 4) {
                Ok(()) => {
                    v.resize(bytes / 4, 0);
                    Some(Box::leak(v.into_boxed_slice()))
                }
                Err(_) => {
                    eprintln!("guifbd: band cache alloc fail {}B", bytes);
                    None
                }
            }
        }
        None => {
            // 行帽按帧宽分档后不足下限（约 2101 宽起每槽行数 < BAND_ROWS_MIN）或帧宽未就绪：带面禁用，
            // 裁剪与现网行为不变（仅无缓存/重放）。2100 宽以下不再走到这里（分档前 1920 宽会）。
            eprintln!(
                "guifbd: band cache rows {} under min {}, disabled",
                band_cache_rows(w as u32),
                BAND_ROWS_MIN
            );
            None
        }
    };

    // —— 自验三步（确定性抽样点：四角内缩 + 中心 + 两个四分位）——
    // 抽样面收敛**蜂格区**（cols×8 × rows×16）：fbcon 铁律——右 w%8 /
    // 底 h%16 sliver 不属 console「一律不触碰」（render.rs 模块头），
    // clear 只盖蜂格面；首跑实踩 @1,598（600 高 → 蜂格 592，底 sliver
    // 是固件残留字节）差分误炸——sliver 内容本服务无权假设。
    // **生产形整段不跑**（开机双模式契约 §8：FBW 的 clear 会清掉 BerryBoot
    // 的第 0 帧；门 = fbinfo 第 10 域 bit 8，旧内核读零 → 照跑）。
    if info.wants_fbw() {
        fbw(&mut con, w, h, stride, fmt);
    }
    // —— 开机面（开机双模式契约 §2/§8；G1 到 G6）：首帧内容在接管 TRANSFER
    // 之前定进缓冲。两种模式共用接管序——先定首帧内容，再 TRANSFER 整幅，
    // 再 SET_SCANOUT，再 RESOURCE_FLUSH（`vio_takeover`）。旧内核（第 10 到
    // 12 域全零）、非 GUI、headless → 不起任何开机面，首帧就是缓冲现状
    // （今天的行为）。——
    // 监督重启的 guifbd：事件环里已有终态记录 = 开机早就到过桌面，此刻缓冲里是活桌面——
    // 不起任何开机面（否则 splash 形会把进度条重放到桌面上）。
    let boot_over = boot_over();
    let face_on = info.face_wanted() && !boot_over;
    if info.face_wanted() && boot_over {
        eprintln!("guifbd: boot face declined why=done");
    }
    let mut splash: Option<Splash> = None;
    let mut blog: Option<BootLog> = None;
    if face_on && info.splash_wanted() {
        match Splash::new(info.form(), w, h, stride / 4, info.frame0_in_buffer(), now_ns()) {
            Some(sp) => {
                // BerryBoot 第 0 帧不在缓冲时自合成黑底、wordmark、空胶囊和 0%。
                // x86 在下方取得启动通道后直接绘入第一个用户 VMO。
                #[cfg(not(target_arch = "x86_64"))]
                let mut sp = sp;
                #[cfg(not(target_arch = "x86_64"))]
                let _ = sp.paint_frame0(fb_bytes(stride, h));
                splash = Some(sp);
            }
            // 表或配置不合法：不起开机面、照今天的行为走；计入自证 = 一行降级
            // 诊断（只在降级路径打，正常 splash 路径零新增串口行）。
            None => eprintln!("guifbd: boot face declined why=table"),
        }
    } else if face_on && info.verbose_wanted() {
        match BootLog::new(w, h, stride / 4, fmt, info.loader_log(&page), now_ns()) {
            Some(mut bl) => {
                // verbose 形首帧：装载器日志 + 环回放的可见窗口画进缓冲（整屏
                // 先铺黑）。
                let _ = bl.first_frame(fb_pixels(stride, h));
                blog = Some(bl);
            }
            // 不起文字面时带上堆的真余量：宿主测试里那笔账是按分配器模型算的，这一行是它的对照源。
            None => eprintln!(
                "guifbd: boot face declined why=logface free={}",
                berry_libc::alloc::heap_free_bytes()
            ),
        }
    }
    // —— B1-b：vgpu 后端起链（交接 'w' ∧ 扫窗见设备才走——Ramfb 相此段
    // 整体短路 = 现役零漂移）。资源 backing = fb 窗**同一物理段**：blit/
    // 蜂格/px() 读回路径全体零改动（ramfb 与 vgpu 双设备同屏一致）。接管序
    // 两段：vio_init 建资源挂 backing → 首帧内容已在缓冲 → vio_takeover
    // （TRANSFER 整幅 → SET_SCANOUT → FLUSH）。
    let vgpu = match backend {
        // 续用装载器留下的活设备：只在开机路上试（监督重启的显示服务不试——
        // 队列早被上一个实例用走，见 `vio_adopt`）。
        Backend::Vgpu => vio_init(w, h, stride, fmt_raw, fb_pa as u64, !boot_over).and_then(|mut v| {
            if vio_takeover(&mut v) {
                Some(v)
            } else {
                None
            }
        }),
        Backend::Ramfb => None,
    };
    // The handoff only granted an MMIO window. Report the transport after
    // takeover, not the requested backend (ramfb can still win here).
    println!("eco: gfx backend={} consumer=guifbd gen={} gpu_kind={} G={} E={} anim_ms={}",
        if vgpu.is_some() { "virtio-gpu" } else { "ramfb" },
        tier.receipt.gen, gfx.gpu_kind(), gfx.gpu_tier() as u8,
        tier.effects.tier as u8, tier.effects.transition_duration_ms);
    if splash.is_some() || blog.is_some() {
        // 接管完成：投递 SYS_GUIFBD（号 21）——角色由 svcmgr 拉起时授予，返回
        // 非零（旧 svcmgr / 旧内核）就忽略，不计不画。
        guifbd::bootface::post_sys_guifbd();
    }
    if let Some(bl) = &blog {
        // 自证行（只在 verbose 形打；G7）：首帧后一行。
        println!("{}{}", LINE_ON, bl.rows());
    }
    // —— 段③：present/hdi 域端点取用（extras[2]/[3]——S2 分发面随行；
    // 0 值 = 协议破缺面，eprintln+park 兜底同 :81-91 款——GFXF 缺失 =
    // smoke FAIL loud）——
    let hpresent = present_srv_h();
    if hpresent == 0 {
        eprintln!("guifbd: no present gift");
        berry_libc::park();
    }
    let hhdi = hdi_srv_h();
    if hhdi == 0 {
        eprintln!("guifbd: no hdi gift");
        berry_libc::park();
    }
    let hpipe = gift3_h();
    if hpipe == 0 {
        // svcmgr 探测门后 extras[1] 恒随行——理论不可达；eprintln loud +
        // park 兜底（FBSERVE ok 缺失 = smoke FAIL）。
        eprintln!("guifbd: no fb pipe gift");
        berry_libc::park();
    }
    #[cfg(target_arch = "x86_64")]
    let mut frames = gui.then(|| x86_frames::Frames::start(splash.take(), w, h, stride, fmt, hpipe));
    let mut srv = Srv::new(con, w, h, stride, fmt, gui, tier, vgpu, panel_cfg, boot_hz, band_cache, splash, blog);
    // —— 四路 serve：wm→present→hdi→console 确定性轮询（第二轮后半起 wm 排最前：契约 S10——
    // 通道里已有的 Table 通知先排到、拉表先发出，present 的帧才轮到；表可能滞后时入途的帧走
    // 暂缓管线、token 照常应答，见模块头 S10 注——present 面**不扣不收**，wmd 的中继不因它等；
    // present 面收到 SUBMIT 后再排一遍 wm，补上「排水 EAGAIN 到收帧」之间被抢占的窄窗，见
    // `poll_present`）；全 EAGAIN 才 wait_many 并等。deadline = min（下次软 vsync 点；now+10s；
    // wm 'm' 交接帽；暂缓帧复查拍）**进调用本身**（A1-a——醒来后补查不够：parked 最长
    // 迟答 10s 且 smoke 抓不住）；命中/到点皆回环顶四路重询（poll-first
    // 无丢唤醒）。wm 槽：AwaitHandle 态 = stdin（'m' 到达可读）、Active
    // 态 = 订阅者事件通道（通知+应答同队列恒 READABLE——BUSY 留拍重试
    // 自愈，不做 WRITABLE 臂）、Disabled 态无槽（n=3 回落）。
    // 零唤醒不变量：无未决请求 = 无主动 send（IDLE 面结构先行）。
    loop {
        if srv.watch_asleep() {
            srv.unref_tick(now_ns()); // one-shot loader resource teardown only
        } else {
            srv.tick_vsync();
            srv.tick_latch();
            srv.tick_boot();
            srv.arb_on_time();
        }
        if srv.poll_wm() {
            continue;
        }
        if srv.poll_present(hpresent) {
            continue;
        }
        if srv.poll_hdi(hhdi) {
            continue;
        }
        #[cfg(target_arch = "x86_64")]
        let activity = match &mut frames {
            Some(pair) => pair.poll(hpipe),
            None => srv.poll_console(hpipe),
        };
        #[cfg(not(target_arch = "x86_64"))]
        let activity = srv.poll_console(hpipe);
        if activity {
            continue;
        }
        let t = now_ns();
        let mut deadline = t + IDLE_CAP_NS;
        if srv.vb_scheduled && srv.vb_next_ns < deadline {
            deadline = srv.vb_next_ns;
        }
        // 开机面活跃期间的节拍臂（splash 每拍 16.7 毫秒 / 揭幕下一步 / verbose
        // 读口节流）；全不活跃 None 零唤醒。
        if let Some(d) = srv.boot_deadline() {
            if d < deadline {
                deadline = d;
            }
        }
        // 续用序收尾臂（装载器那份资源到了时刻就撤——见 `Srv::unref_tick`）。
        if let Some(d) = srv.vgpu.as_ref().and_then(|v| v.unref_at_ns) {
            if d < deadline {
                deadline = d;
            }
        }
        // P2 在途 latch 臂（呈现拍最迟醒——parked callback/release 不悬）。
        if let Some(p) = srv.pending_ref() {
            if p < deadline {
                deadline = p;
            }
        }
        // P6 自刷新重扫臂（armed/parked 在席 + max_interval 窗到点——
        // 零听众不排，零唤醒优先）。
        if srv.panel.per_frame()
            && srv.p6_last_scan_ns != 0
            && (srv.vb_armed || srv.vb_parked)
        {
            let r = srv.p6_last_scan_ns + srv.panel.max_interval_ns();
            if r < deadline {
                deadline = r;
            }
        }
        // 刀3 仲裁醒臂（A5 驻留到点 / A6 窗到期；停帧态 None 零醒）。
        if let Some(w) = srv.arb.next_wake(t) {
            if w < deadline {
                deadline = w;
            }
        }
        // An OFF Watch has no pending frames or parked requests. Suppress
        // the ordinary idle watchdog and all periodic panel deadlines, but
        // retain bounded one-shot cleanup and the boot handoff deadline.
        if srv.watch_asleep() {
            deadline = srv.vgpu.as_ref().and_then(|v| v.unref_at_ns).unwrap_or(u64::MAX);
        }
        // wm 'm' 交接帽臂（AwaitHandle 态——10s 帽到点自醒落 Disabled；
        // 他态无此臂）。
        if srv.wm.state == WmPrivState::AwaitHandle && srv.wm.await_deadline_ns < deadline {
            deadline = srv.wm.await_deadline_ns;
        }
        // wm 等待槽（Disabled = 无活柄——关柄入 wait 集 = 整体 -EBADF
        // trap，禁入；n 随态回落，Disabled 相恰 = 批B 前三路形态）。
        let hwm = match srv.wm.state {
            WmPrivState::AwaitHandle => stdin_h(),
            WmPrivState::Active => srv.wm.evt,
            WmPrivState::Disabled => 0,
        };
        let hs = [hpresent, hhdi, hpipe, hwm];
        let sigs = [SIGNAL_READABLE, SIGNAL_READABLE, SIGNAL_READABLE, SIGNAL_READABLE];
        let wn = if hwm != 0 { 4 } else { 3 };
        let mut idx = 0usize;
        let mut obs = 0u64;
        let s = berry_object_wait_many(
            hs.as_ptr(),
            sigs.as_ptr(),
            wn,
            deadline,
            &mut idx,
            &mut obs,
        );
        if s == BERRY_ERR_TIMEDOUT && srv.watch_asleep() {
            srv.watch_timeouts = srv.watch_timeouts.saturating_add(1);
        }
        if s != 0 && s != BERRY_ERR_TIMEDOUT {
            trap(); // 到点 = 空闲重臂/vsync fire（回环顶兜底）；余错 = 死亡面
        }
    }
}

/// 自陷：读未映射地址 → D-abort(lower) → `user_fault_exit` 只死自己
/// （fsmgr 同款——链断 loud，`FBSERVE ok` 缺失 = smoke FAIL 兜底）。
#[cold]
fn trap() -> ! {
    // SAFETY: 故意触发的未映射读（0x4000_0000 与用户布局无交集——家族惯例值）。
    unsafe { core::ptr::read_volatile(0x4000_0000usize as *const u64) };
    loop {
        core::hint::spin_loop();
    }
}

#[cfg(target_arch = "x86_64")]
#[path = "x86_frames.rs"]
mod x86_frames;

// ---- x86 desktop（12.9f）：launcher 的 SUBMIT 随行帧句柄是 supervisor 合成的 ServiceFb 租约名 ----
// 固定窗没有通用 VMO_GET_SIZE 面：租约帧的几何由内核按整幅固定映射（RW/NX、4MiB 槽位、
// 恰 READ|WRITE）执法，`submit` 的容量门对它按名直取；像素仍走下方同一 blit 路——
// `berry_vmo_read` → IPC_VMO_READ 由 supervisor 从 guifbd 自有的 backing 拷入 bounce。
// 上面那行以 `cfg!` 同行折叠：ARM64 guifbd 须与基线逐字节一致（行号进 panic Location
// 元数据），非 x86 产物零代码。
#[cfg(target_arch = "x86_64")]
fn frame_lease_name(h: Handle) -> bool {
    const FRAME_VMAR: u32 = 0x1_6000; // arch/x86_64 efi_window.rs `ServiceFb::VMAR`
    (FRAME_VMAR + 1..=FRAME_VMAR + 2).contains(&h)
}

/// 非 x86 目标的占位：调用点被 `cfg!` 常量折叠，永不执行。
#[cfg(not(target_arch = "x86_64"))]
fn frame_lease_name(_h: Handle) -> bool {
    false
}
