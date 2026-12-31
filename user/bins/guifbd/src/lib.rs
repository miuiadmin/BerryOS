//! guifbd lib —— B1-b+c vgpu 后端纯面（显示与加速体系 02 号 §3.2 落法、
//! `research/显示与加速体系设计/02-...-v1.0.md` §6 刀序 B1-b/c）。
//!
//! lib/bin 双面 crate（gui-inputd 先例）：本文件 = **无 syscall 的可测面**
//! （host `cargo test`——依赖 berry-gpuproto/berry-guiproto/berry-virtio
//! 三纯 crate）；guest 入口（真 virtio-gpu 设备链 + berry-libc/berry-sys
//! syscall 面）在 `src/main.rs` 壳 + `src/guest.rs`。纯面五件：
//!
//! 1. **后端分派**（[`backend_from_handoff`]）：boot 探测的交接协议——
//!    svcmgr 预拉 guifbd 后把 virtio-mmio 窗映进子空间 `VIRTIO_MMIO_VA`
//!    （`ChildHandles::hv`——mmio_vmo 单窗槽已归 fb 窗，第二窗走父侧
//!    后映射），经 stdin 通道发 [`HANDOFF_VGPU`] 单字节交接；guifbd 首个
//!    syscall = 读该字节（窗未映先读窗 = D-abort——读字节是序保证，非
//!    数据面）。无窗/旧 svcmgr（feeder EOF）→ Ramfb 零漂移。
//! 2. **INDIRECT 链构造**（[`chain_put`]）：控制队列命令/响应同步对的
//!    间接描述符表（`DESC_F_INDIRECT`——02 号 §3.2 坑①，ATTACH_BACKING
//!    的 mem_entry 随行面；v1 backing = fb 窗连续物理段单 entry，8KB 级
//!    per-page 表挂 v2，间接表是统一传输面）。
//! 3. **提交序**（[`INIT_SEQ`]/[`frame_flush_cmds`]）：初始化链四命令序
//!    （GET_DISPLAY_INFO → CREATE_2D → ATTACH_BACKING → SET_SCANOUT——
//!    QEMU `virtio_gpu_set_scanout` 对 scanout 资源 require_backing，序
//!    反了即 RESP_ERR_INVALID_RESOURCE_ID）与帧提交序（全帧
//!    TRANSFER_TO_HOST_2D → RESOURCE_FLUSH——Linux `virtgpu_plane.c` dumb
//!    bo 同构流的 v1 全帧退化形，per-rect 挂 v2）。
//! 4. **v2 帧批面**（per-rect flush + 异步发车——12 号 §4.3 模型）：
//!    [`rects_clip_into`]（damage 裁剪+包络）/[`frame_flush_batch`]（K×
//!    TRANSFER 逐矩形 + 1×FLUSH 包络，fence 置 FLUSH 头）/`batch_resps_ok`
//!    （回执桶延迟消费校验）。协议定谳：FLUSH/TRANSFER 每命令恰一矩形
//!    （uapi 无 N-rect 数组形）——「FLUSH 带矩形数组」不在协议面，包络
//!    是合法同构形（Linux `virtgpu_plane.c` 同款）。
//! 5. **带合成 v1 纯面**（波3 批B）：[`classify_surface`]（surface 六档
//!    分类——快照本地查表零 RPC）/[`plan_bands`]（快照带集规划：3 窗口
//!    带槽 + 底常量 fallback 槽）/[`band_replay_plan`]（SERVICE→SYSTEM
//!    定序的 damage∩带 重放计划——FULL 帧恒触发）/[`replay_rows_u32`]
//!    （A==0 透明键跳写的行重放）。guest 侧缓存写入与重放已随批B 接线
//!    消费（本面 host 可测纯逻辑）。
//! 6. **带区两层合成纯面**（系统栏与安全区规范 v1.0 第四节：铺到边的应用把
//!    像素画到系统带下面、符号墨按覆盖率叠上去）：[`SurfaceClass::SysInk`]
//!    （墨面分类）/[`plan_band_carve`]（带缓存块内重划出每槽 `under`+`mask`
//!    ——不新分配）/[`compose_row_u32`]（一行两层合成）/[`fg_edge_to_edge_ink`]
//!    （前台铺到边窗的墨色）；遮挡规则对铺到边主体与带旗 APP 窗两处放宽。
//!    不带旗的窗与旧表逐字节不变。
//!
//! 纯函数纪律（berry-virtio/berry-gpuproto 同款）：零分配、零 unsafe、
//! 编不出就拒绝（None）不截断。
//!
//! 开机双模式（契约 2026-11-30；车道 guifbd）：本文件之上再加两个模块——
//! [`bootface`]（splash 形开机面：fbinfo 页解析、词表折表、事件映射、节流、
//! 揭幕状态机、α 混合像素式；musl 侧胶水 `Splash`）与 [`bootlog`]（verbose
//! 形文字面：停绘条件、心跳、像素画家、整幅滚动、脏区、自证行前缀；musl
//! 侧胶水 `BootLog`）。两模块的纯面 host 可测，胶水 `cfg(target_env = "musl")`
//! 门控；BootLog 另在宿主测试中编译以复验回包和增量重画。

#![cfg_attr(not(test), no_std)]
extern crate alloc;

use berry_fbcon::render::PixelFormat;
use berry_guiproto as gp;
use berry_gpuproto as vgp;

/// FBW 自检与后续串口转屏必须使用和 Bootlog 相同的字形。
pub fn console(fb: &mut [u8], w: usize, h: usize, stride: usize, fmt: PixelFormat)
    -> Option<berry_fbcon::render::Fbcon<'_>>
{
    Some(berry_fbcon::render::Fbcon::new(fb, w, h, stride, fmt)?.with_glyphs(berry_confont::ascii))
}

/// Serial mirror, not the verbose boot face. The screen is allocated only for
/// non-GUI writes. Never allocate a message string or put a frame on the stack.
#[derive(Default)]
pub struct ConsoleText {
    cells: alloc::vec::Vec<berry_confont::vt::Cell>,
    terminal: Option<berry_confont::vt::Terminal>,
}

impl ConsoleText {
    pub fn write(
        &mut self,
        con: &mut berry_fbcon::render::Fbcon<'_>,
        bytes: &[u8],
        fg: (u8, u8, u8),
        bg: (u8, u8, u8),
    ) {
        use berry_confont::vt::{bitmap, Pen, Terminal};
        let (cols, rows) = (con.cols(), con.rows());
        let rgb = |(r, g, b)| u32::from_be_bytes([0, r, g, b]);
        let channels = |c: u32| ((c >> 16) as u8, (c >> 8) as u8, c as u8);
        if self.terminal.as_ref().map(Terminal::geometry) != Some((cols, rows)) {
            let pen = Pen::rgb(rgb(fg), rgb(bg));
            self.cells.clear();
            if self.cells.try_reserve_exact(cols * rows).is_err() {
                // Memory pressure must not take down the display service.
                self.terminal = None;
                return;
            }
            self.cells.resize(cols * rows, pen.cell(0));
            self.terminal = Terminal::new(cols, rows, pen, false);
        }
        if let Some(t) = self.terminal.as_mut() {
            t.write(&mut self.cells, bytes, |i, cell| {
                if let Some(g) = bitmap(cell, &mut [0; 32]) {
                    con.put_bitmap_at(i % cols, i / cols, g, channels(cell[1]), channels(cell[2]));
                }
            });
        }
    }
}

#[test]
fn split_utf8_wraps_and_scrolls_whole_glyphs() {
    const STRIDE: usize = 3 * 8 * 4 + 4;
    let mut fb = [0x55; STRIDE * 32];
    let fmt = PixelFormat::Rgbx;
    let mut con = console(&mut fb, 24, 32, STRIDE, fmt).unwrap();
    let mut stream = ConsoleText::default();
    for b in "AB中C\n文".bytes() {
        stream.write(&mut con, &[b], (255, 255, 255), (0, 0, 0));
    }
    for (row, c) in ['中', '文'].into_iter().enumerate() {
        let g = berry_confont::wide(c as u32).unwrap();
        for y in 0..16 {
            let start = (row * 16 + y) * STRIDE;
            for x in 0..24 {
                let bits = match x / 8 {
                    0 | 1 => g[2 * y + x / 8],
                    _ if row == 0 => berry_confont::ascii(b'C').unwrap()[y],
                    _ => 0,
                };
                let v = if bits & (0x80 >> (x % 8)) == 0 { 0 } else { 255 };
                let i = start + x * 4;
                assert_eq!(&fb[i..i + 4], &fmt.pack(v, v, v).to_le_bytes());
            }
            assert_eq!(&fb[start + 96..start + STRIDE], &[0x55; 4]);
        }
    }
}

#[test]
fn console_fallback_and_utf8_recovery() {
    let mut fb = [0u8; 32 * 16];
    let fmt = PixelFormat::Rgbx;
    let fg = (255, 255, 255);
    let bg = (0, 0, 0);
    let mut con = console(&mut fb, 8, 16, 32, fmt).unwrap();
    let mut stream = ConsoleText::default();
    for bytes in ["中".as_bytes(), "🫐".as_bytes(), &[0xff]] {
        stream.write(&mut con, bytes, fg, bg);
        for (y, bits) in berry_confont::placeholder().iter().enumerate() {
            for x in 0..8 {
                assert_eq!(fb[y * 32 + x * 4] != 0, bits & (0x80 >> x) != 0);
            }
        }
        con = console(&mut fb, 8, 16, 32, fmt).unwrap();
    }
    stream.write(&mut con, b"\xe4", fg, bg);
    stream.write(&mut con, b"A", fg, bg);
    let mut expected = [0u8; 32 * 16];
    console(&mut expected, 8, 16, 32, fmt).unwrap().put_str("A", fg, bg);
    assert_eq!(fb, expected);
}

#[test]
fn console_renders_shared_ascii_pixels() {
    const STRIDE: usize = 8 * 4;
    for ch in b' '..=b'~' {
        let mut fb = [0u8; STRIDE * 16];
        let fmt = PixelFormat::Rgbx;
        let mut con = console(&mut fb, 8, 16, STRIDE, fmt).unwrap();
        con.put_str(core::str::from_utf8(&[ch]).unwrap(), (255, 255, 255), (0, 0, 0));
        for (y, &bits) in berry_confont::ascii(ch).unwrap().iter().enumerate() {
            for x in 0..8 {
                let i = y * STRIDE + x * 4;
                let v = if bits & (0x80 >> x) != 0 { 255 } else { 0 };
                assert_eq!(&fb[i..i + 4], &fmt.pack(v, v, v).to_le_bytes(), "ch={ch} ({x},{y})");
            }
        }
    }
}

/// WM 事件接入后的最小可观测状态（不触碰合成/输入；仅记录最近有效度量）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WmMetricsState {
    pub configure: Option<gp::WmConfigureMetrics>,
    pub display: Option<gp::WmDisplayMetrics>,
}

impl WmMetricsState {
    pub const EMPTY: Self = Self { configure: None, display: None };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WmMetricsApply {
    Ignored,
    Unsupported,
    Updated,
}

/// 仅在已持有 WM 事件能力的会话中接纳新事件；解析层已完成严格长度/值域校验。
/// 其他 WM 事件保持原有静默路径，Configure/DisplayMetrics 只更新可观测快照，
/// 不伪造物理唤醒、不改变合成与输入路由。
pub fn apply_wm_metrics(
    state: &mut WmMetricsState,
    event: &gp::WmEvt,
    has_capability: bool,
) -> WmMetricsApply {
    let next = match event {
        gp::WmEvt::Configure(v) => {
            if !has_capability { return WmMetricsApply::Unsupported; }
            state.configure = Some(*v);
            true
        }
        gp::WmEvt::DisplayMetrics(v) => {
            if !has_capability { return WmMetricsApply::Unsupported; }
            state.display = Some(*v);
            true
        }
        _ => false,
    };
    if next { WmMetricsApply::Updated } else { WmMetricsApply::Ignored }
}
use berry_virtio as vio;

pub mod bootface;
pub mod bootlog;
pub mod completion;

/// 交接字节：virtio 窗已映进本进程空间（svcmgr 后映射成功后发）。
pub const HANDOFF_VGPU: u8 = b'w';
/// 交接字节：无窗面（H_MMIO 缺席/映射失败——fb 相内理论不可达的防御档，
/// svcmgr 恒发本值兜底，guifbd 收到即走 Ramfb）。
pub const HANDOFF_NONE: u8 = b'n';

/// 后端分派产物。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// 现役 ramfb 路径（FB_VA 直写 = QEMU ramfb 设备扫描 GOP DRAM）。
    Ramfb,
    /// virtio-gpu 2D 路径（资源 = fb 窗同一物理段 backing，帧提交走
    /// TRANSFER + FLUSH 控制队列对）。
    Vgpu,
}

/// 交接字节 → 后端（Some(`HANDOFF_VGPU`) → Vgpu；None（旧 svcmgr feeder
/// EOF）/其它任意值 → Ramfb——**缺省安全**：交接面任何破绽都落回现役
/// 行为而非死路）。
pub fn backend_from_handoff(b: Option<u8>) -> Backend {
    match b {
        Some(HANDOFF_VGPU) => Backend::Vgpu,
        _ => Backend::Ramfb,
    }
}

// —— DMA VMO 布局（两页：page0 = virtqueue 整环，page1 = 命令/响应/间接
// 表三缓冲——vblk「整 virtqueue 落一页」几何承诺延承，02 号 §3.2 坑①
// 的解法=间接表把链挪出 ring 页）——

/// virtqueue 页偏移（desc/avail/used 整环 ≤ 646B）。
pub const DMA_RING_OFF: u64 = 0;
/// 命令/响应缓冲页偏移。
pub const DMA_BUF_OFF: u64 = 4096;
/// page1 内：命令帧偏移（最大 56B = TRANSFER_TO_HOST_2D）。
pub const CMD_OFF: u64 = 0;
/// page1 内：响应帧偏移（容量 [`RESP_CAP`]——DISPLAY_INFO 408B 为最大）。
pub const RESP_OFF: u64 = 64;
/// page1 内：间接描述符表偏移（容量 [`CHAIN_MAX`] × 16B = 256B）。
pub const IND_OFF: u64 = 512;
/// 响应帧容量 = `RESP_DISPLAY_INFO_SZ`（408B；EDID 1056B 不在 v1 面）。
pub const RESP_CAP: usize = vgp::RESP_DISPLAY_INFO_SZ;
/// 间接表容量（= qsize 16——QEMU `virtqueue_pop` 对间接链的链长帽同
/// vring.num，越帽 = 设备侧丢链）。
pub const CHAIN_MAX: usize = 16;

/// 间接描述符表项（纯面视图：addr/len/write——guest 侧按序展成 DESC 条目）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChainEnt {
    pub addr: u64,
    pub len: u32,
    /// true = device-write（响应缓冲）。
    pub write: bool,
}

/// 构造间接描述符表：entries 按序占表（非末项置 NEXT 且 next = i+1 表内
/// 下家——Linux virtio_ring 间接表同款保守形，邻接序与 next 域双满足；
/// 末项收链 NEXT/next 归 0）；越 [`CHAIN_MAX`] 或表切片不足 → None。返回
/// 表字节长（entries × 16）。LE 布局与 berry-virtio `put_desc` 同构
/// （addr u64 + len u32 + flags u16 + next u16），但表在 ring 页外——
/// berry-virtio 的 put 绑定 RingLayout，此处独立成面供 host 钉板。
pub fn chain_put(table: &mut [u8], entries: &[ChainEnt]) -> Option<usize> {
    if entries.is_empty() || entries.len() > CHAIN_MAX {
        return None;
    }
    let total = entries.len() * vio::DESC_SZ;
    if table.len() < total {
        return None;
    }
    for (i, e) in entries.iter().enumerate() {
        if e.len == 0 || e.addr == 0 {
            return None; // 零长/零址描述符 = 传输面畸形,编不出就拒绝
        }
        let last = i + 1 == entries.len();
        let off = i * vio::DESC_SZ;
        table[off..off + 8].copy_from_slice(&e.addr.to_le_bytes());
        table[off + 8..off + 12].copy_from_slice(&e.len.to_le_bytes());
        let flags = if e.write { vio::DESC_F_WRITE } else { 0 }
            | if last { 0 } else { vio::DESC_F_NEXT };
        let next = if last { 0 } else { (i + 1) as u16 };
        table[off + 12..off + 14].copy_from_slice(&flags.to_le_bytes());
        table[off + 14..off + 16].copy_from_slice(&next.to_le_bytes());
    }
    Some(total)
}

/// v1 backing 形态：fb 窗是 boot 授能的**连续物理段**（RamDxe
/// AllocatePages 产物，`create_mmio(fb_pa, ceil_page(stride×h))` 包窗）——
/// ATTACH_BACKING 的 mem_entry 表 = 单 entry 恰覆盖帧字节。None 拒面：
/// 零长 / fb_bytes 超 u32 / pa=0。1080P = 8,294,400B 单段；per-page 表
/// （非连续 anon VMO backing，02 号 §3.2 坑① 的 8KB 级形态）挂 v2 动态
/// 分辨率刀。
pub fn attach_entry(fb_pa: u64, fb_bytes: u64) -> Option<(u64, u32)> {
    if fb_pa == 0 || fb_bytes == 0 || fb_bytes > u32::MAX as u64 {
        return None;
    }
    Some((fb_pa, fb_bytes as u32))
}

/// 初始化链命令序（wire kind 面——guest 侧按此序发车，QEMU 完成语义全
/// 即答）：GET_DISPLAY_INFO 先行验传输往返（带载荷响应），CREATE_2D 起
/// 资源，ATTACH_BACKING 挂 backing，SET_SCANOUT 绑 scanout（对资源
/// require_backing——QEMU `virtio_gpu_do_set_scanout` 源码序执法）。
pub const INIT_SEQ: [u32; 4] = [
    vgp::CMD_GET_DISPLAY_INFO,
    vgp::CMD_RESOURCE_CREATE_2D,
    vgp::CMD_RESOURCE_ATTACH_BACKING,
    vgp::CMD_SET_SCANOUT,
];

/// 复位初始化时自建资源的号（复位后设备资源表已空）。
pub const RES_RESET: u32 = 1;
/// 续用装载器留下的活设备时自建资源的号：装载器那份 1 号资源还在扫描输出
/// 上，切换之前两份并存，号不能撞（撞了设备回 `RESP_ERR_INVALID_RESOURCE_ID`）。
pub const RES_ADOPT: u32 = 2;

/// 设备状态是不是「装载器离开时的样子」——恰为四位全置（[`vio::ST_LIVE`]）。
/// 多一位（设备自断后的 `NEEDS_RESET`）、少一位（上一个驱动没走到
/// DRIVER_OK）都不算，一律走复位初始化。
pub fn device_left_live(status: u32) -> bool {
    status == vio::ST_LIVE
}

/// 本实例命令里填的资源号：续用 2 号、复位初始化 1 号。
pub fn resource_id(adopted: bool) -> u32 {
    if adopted {
        RES_ADOPT
    } else {
        RES_RESET
    }
}

/// 帧提交序两命令帧（全帧 v1：r = {0,0,w,h}、offset=0——QEMU
/// `virtio_gpu_transfer_host_2d` 整宽快路单发 `iov_to_buf(stride×h)`，
/// guest 侧 stride 须 = w×4〔packed 几何，guest 侧执法〕）。out 切片须
/// ≥ 56+48；返回 (transfer 长, flush 长)。**序即正确性**：TRANSFER 先
/// FLUSH 后（flush 只把已上传像素交 `qemu_console_update`——先 flush
/// 后 transfer = 设备侧呈现旧帧 + 本帧延迟一拍）。
///
/// v2 起 guest 帧提交走 [`frame_flush_batch`]（批编帧+异步发车）；本函数
/// 保留为 v1 全帧对的编码钉板（全帧回退形态的 host 回归锚——批形式 K=1
/// 全帧矩形与本对逐字节相容，见 `frame_flush_batch_full_matches_v1` 测）。
pub fn frame_flush_cmds(out: &mut [u8], w: u32, h: u32, resource_id: u32) -> Option<(usize, usize)> {
    let full = vgp::Rect::new(0, 0, w, h);
    let n_t = vgp::encode_transfer_to_host_2d(
        out,
        &vgp::CtrlHdr::new(vgp::CMD_TRANSFER_TO_HOST_2D),
        &vgp::TransferToHost2d { r: full, offset: 0, resource_id },
    )?;
    let n_f = vgp::encode_resource_flush(
        &mut out[n_t..],
        &vgp::CtrlHdr::new(vgp::CMD_RESOURCE_FLUSH),
        &vgp::ResourceFlush { r: full, resource_id },
    )?;
    Some((n_t, n_f))
}

// —— v2 帧批面（per-rect flush + 异步发车——12 号 §4.3 模型落法）——
//
// 协议定谳（如实）：TRANSFER_TO_HOST_2D 与 RESOURCE_FLUSH **每命令恰一
// 矩形**——uapi `virtio_gpu_resource_flush` 无 N-rect 数组形（berry-gpuproto
// 冻结面同构）。per-rect 帧提交 = K×TRANSFER（逐矩形，offset = y×stride +
// x×4）+ 1×FLUSH（包络）——Linux `virtgpu_plane.c` 同构（dumb bo 路：
// damage 逐 clip transfer_to_host_2d，resource_flush 单发包络）。矩形合并
// （包络内空洞剔除/条带并）挂 v3。

/// 单帧 damage 矩形帽 = berry-guiproto `DAMAGE_MAX`（两 crate 均冻结，值在
/// 此单源给批形状；guest 侧编译期断言互钉）。
pub const FLUSH_RECT_MAX: usize = 8;
/// 单帧批命令帽 = K×TRANSFER + 1×FLUSH 包络（≤ virtqueue qsize 16——单帧
/// 在途的结构背压保证，见 guest `submit_frame` 注）。
pub const FRAME_CMD_MAX: usize = FLUSH_RECT_MAX + 1;
/// 批命令槽步长（64B——最大命令帧 56B 圆整；page1 内连排）。
pub const ACMD_SZ: usize = 64;
/// page1 内批命令区偏移（v1 同步三缓冲区之后：CMD 0..64 / RESP 64..472 /
/// IND 512..768）。
pub const ACMD_OFF: u64 = 768;
/// 批响应桶偏移（逐命令 [`vgp::RESP_OK_NODATA_SZ`] = 24B 连排——设备逐链
/// 回写各自槽，回收时单次读回）。
pub const ARESP_OFF: u64 = 1344;
/// 批间接表区偏移（逐命令 2 entry × [`vio::DESC_SZ`] = 32B 连排）。
pub const AIND_OFF: u64 = 1560;

/// damage 矩形裁剪进 `dst`（与 fb 几何 (w,h) 求交，空集丢弃）+ 包络并集。
/// 返回 None = src 超 dst 容（调用方 bug 拒面）；Some((kept, env))——
/// kept == 0 时 env 为全零哨兵（全界外 = blit 零写入，「无 damage 不提交」
/// 的诚实 no-op 判据）。裁剪语义与 guest blit 路同构：交域
/// [x, min(x+w, w)) × [y, min(y+h, h)) 非空才留（u64 和防 u32 溢出后回夹）。
pub fn rects_clip_into(
    dst: &mut [vgp::Rect],
    src: &[vgp::Rect],
    w: u32,
    h: u32,
) -> Option<(usize, vgp::Rect)> {
    if src.len() > dst.len() {
        return None;
    }
    let mut kept = 0usize;
    let (mut ex0, mut ey0, mut ex1, mut ey1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for &r in src {
        let x1 = ((r.x as u64 + r.width as u64).min(w as u64)) as u32;
        let y1 = ((r.y as u64 + r.height as u64).min(h as u64)) as u32;
        if r.x >= w || r.y >= h || x1 <= r.x || y1 <= r.y {
            continue; // 界外/零面积：裁剪空集丢弃（guest blit 路 continue 同款）
        }
        ex0 = ex0.min(r.x);
        ey0 = ey0.min(r.y);
        ex1 = ex1.max(x1);
        ey1 = ey1.max(y1);
        dst[kept] = vgp::Rect::new(r.x, r.y, x1 - r.x, y1 - r.y);
        kept += 1;
    }
    let env = if kept > 0 {
        vgp::Rect::new(ex0, ey0, ex1 - ex0, ey1 - ey0)
    } else {
        vgp::Rect::new(0, 0, 0, 0)
    };
    Some((kept, env))
}

/// v2 帧批编帧（异步发车面）：`rects`（已裁剪界内）逐个
/// TRANSFER_TO_HOST_2D 落槽 i（槽 i @ i×[`ACMD_SZ`]，offset = y×stride +
/// x×4——QEMU `virtio_gpu_transfer_host_2d` 行循环口径 src = offset +
/// stride×h），末槽 RESOURCE_FLUSH（包络，FLAG_FENCE + fence_id——QEMU 2D
/// 即答路径回执回显 fence_id〔`virtio_gpu_ctrl_response`〕，批身份正向校验
/// 锚）。返回命令数（K+1）。拒面：rects 空/超 [`FLUSH_RECT_MAX`]/任一矩形
/// 或包络零面积/越界（QEMU 对越界 TRANSFER/FLUSH 回
/// RESP_ERR_INVALID_PARAMETER——编帧侧预拒）/out 切片不足。**序即正确性**：
/// TRANSFER 全部先于 FLUSH（同批内设备 FIFO 处理序）。
pub fn frame_flush_batch(
    out: &mut [u8],
    resource_id: u32,
    w: u32,
    h: u32,
    rects: &[vgp::Rect],
    envelope: &vgp::Rect,
    fence_id: u64,
) -> Option<usize> {
    if rects.is_empty() || rects.len() > FLUSH_RECT_MAX {
        return None;
    }
    if out.len() < FRAME_CMD_MAX * ACMD_SZ {
        return None;
    }
    let inb = |r: &vgp::Rect| {
        r.width > 0
            && r.height > 0
            && (r.x as u64 + r.width as u64) <= w as u64
            && (r.y as u64 + r.height as u64) <= h as u64
    };
    if !rects.iter().all(|r| inb(r)) || !inb(envelope) {
        return None;
    }
    let stride = w as u64 * 4;
    for (i, &r) in rects.iter().enumerate() {
        let off = i * ACMD_SZ;
        let offset = stride * r.y as u64 + 4 * r.x as u64;
        vgp::encode_transfer_to_host_2d(
            &mut out[off..off + ACMD_SZ],
            &vgp::CtrlHdr::new(vgp::CMD_TRANSFER_TO_HOST_2D),
            &vgp::TransferToHost2d { r, offset, resource_id },
        )?;
    }
    let off = rects.len() * ACMD_SZ;
    vgp::encode_resource_flush(
        &mut out[off..off + ACMD_SZ],
        &vgp::CtrlHdr::new(vgp::CMD_RESOURCE_FLUSH).with_fence(fence_id),
        &vgp::ResourceFlush { r: *envelope, resource_id },
    )?;
    Some(rects.len() + 1)
}

/// 等设备应答的自旋窗：门铃之后这么久之内不睡，紧凑轮询（判步
/// [`berry_virtio::wait_step`]）。同步命令与帧回收共用一个窗。QEMU 的 2D 控制
/// 命令在门铃之后几十微秒内答完，整幅上传（1088×1920）在设备侧要 0.76 到 1.83
/// 毫秒（迹点里整幅上传到下一条命令的间隔，21 靴），三毫秒的窗罩得住并留一毫秒
/// 余量。帧批里也有整幅（首帧与揭幕的每一步），窗短了每一整幅都要多睡一步。
///
/// 旧形一律「首查不中就睡 1 毫秒」。这一睡在开机那一会儿最亏：处理器被别的任务整片
/// 占着时，睡下去就要等占着的任务时间片走完才排得回来。2026-11-30 迹点实测：改之前
/// 七靴里显示服务从第一条命令到切上扫描源要 105 到 223 毫秒（四靴头两条命令就隔了
/// 100 毫秒以上），只改这一处时六靴都是 1.0 到 1.8 毫秒。
pub const WAIT_SPIN_NS: u64 = 3_000_000;
/// 自旋段之后一步的睡眠时长（与旧形的步长相同）。
pub const WAIT_SLEEP_STEP_NS: u64 = 1_000_000;

/// 回执桶校验（延迟消费面）：批 n 命令的响应连排桶（n×
/// [`vgp::RESP_OK_NODATA_SZ`]）逐个须 RESP_OK_NODATA，且**末命令**（FLUSH）
/// 回执回显 FLAG_FENCE + fence_id（批身份正向锚——槽与链一一对应，末槽
/// 恒为 FLUSH）。任一错误族/缺回显/回显错值/桶截断 → false（调用方定死法
/// ——停刷不杀服务，v1 `dead` 语义延承）。
pub fn batch_resps_ok(resps: &[u8], n: usize, fence_id: u64) -> bool {
    let sz = vgp::RESP_OK_NODATA_SZ;
    if n == 0 || n > FRAME_CMD_MAX || resps.len() < n * sz {
        return false;
    }
    for i in 0..n {
        let hdr = match vgp::parse_resp_nodata(&resps[i * sz..(i + 1) * sz]) {
            Some(hd) => hd,
            None => return false, // 错误族/未知 kind：parse_resp_nodata 恰长+kind 双门
        };
        if i + 1 == n
            && (hdr.flags & vgp::FLAG_FENCE == 0 || hdr.fence_id != fence_id)
        {
            return false;
        }
    }
    true
}

// ==========================================================================
// 波3 批B 带合成 v1 纯面（SPEC-batchB §1/§3/§4——surface 分类 / 带集规划 /
// 重放计划 / 行重放；快照为本地状态零 RPC，guest 侧后续实施段接线消费）
// ==========================================================================

/// 带缓存槽数：3 窗口带槽（快照序）+ 1 底常量 fallback 带（[`plan_bands`]
/// 布局——槽 3 恒归 fallback，窗口带永不越槽 2）。
pub const BAND_SLOTS: usize = 4;
/// 单带高帽（px）：盖得住 1080P 竖屏显示比例 140% 时的导航带（45vp × 4.2 = 189 行）与状态栏
/// （39vp × 4.2 = 164 行）。2026-12-05 显示适配与设计令牌底座第 4 步从 160 抬到这里——两层合成
/// 的划区是「每槽行帽 × 2 − 两条带的底层与墨」，行帽 160 只够显示比例 100% 那一档
/// （105 行 × 密度 ≤ 320）；1088 宽 225 行的总量 3,916,800 B 仍在 [`BAND_CACHE_BYTES_MAX`] 内，
/// 1536 宽起行帽由门定、不受这一常量影响。超帽窗（如 softimed 全高 780px）不进带集——
/// [`plan_bands`] warn 置位、guest 侧 loud 一次。
pub const BAND_H_CAP: u32 = 225;
/// 带缓存门所依的堆容量：= berry-libc `heap-4m` 档的 `HEAP_SIZE`
/// （`user/berry-libc/src/alloc.rs`）——显示服务静态堆的整幅，带缓存是这堆里
/// 最大的单一住户。两处真源由 guest 侧 `guest.rs` 的编译期钉板连死（musl
/// 镜像每次构建都编 `guest.rs`，berry-libc 换档而不改这里即构建红）；宿主
/// 测试面拿不到 berry-libc（按目标门控），只能钉数值。
pub const BAND_CACHE_HEAP: usize = 4 << 20;
/// 带缓存门之外给堆的其余用户留的保留额（256 KiB）。门等于整堆时
/// （2026-12-01 前）堆里别无他物：1920 宽带缓存 4,177,920 B 分完只剩
/// 12,240 B，verbose 文字面第一笔分配（行环 512×192 B）就要 98,304 B——串口
/// `guifbd: boot face declined why=logface`，横屏 1920×1080 的文字面起不来。
/// 保留额逐项盖住（含分配器 16 B 块头与 16 B 对齐，账由宿主测试
/// `band_cache_reserve_covers_components` 钉）：
/// - fbinfo 页 4,096 B（`guest.rs` `page.try_reserve_exact(4096)`）；
/// - verbose 文字面约 230 KiB：行环 [`berry_bootlog::DEFAULT_CAP`] 512 ×
///   [`berry_bootlog::LINE_BYTES`] 192 = 98,304、op=8 跟随缓冲
///   [`berry_bootlog::FOLLOW_V2_HDR_BYTES`] 328 + 128 KiB 数据 = 131,456、
///   `Face` 本体 248；
/// - splash 面约 4,304 B：`BOOT_EV_CAP` 4,112 + 词表折表 `Table`（小）；
/// - 零碎约 2 KiB（stdout 行缓冲、`String::from_utf8_lossy` 串）。
/// 合计约 240 KiB，余约 16 KiB 给以后的小常驻件。与文字面互斥的 splash 面
/// 也算在内（上估）。
pub const BAND_CACHE_RESERVE: usize = 256 << 10;
/// 带缓存总量启动门 = [`BAND_CACHE_HEAP`] − [`BAND_CACHE_RESERVE`]（3.75 MiB）：
/// boot 一次性堆分配前经 [`band_cache_bytes`] 执法，超门或分配失败 → 带面
/// 禁用 loud（裁剪与现网行为不变，仅无缓存/重放）。门不再是整堆——留给
/// fbinfo 页与开机面；凡带缓存启用的宽度，页与带缓存落堆之后文字面装得下
/// （宿主测试 `band_cache_enabled_implies_boot_face_fits` 钉）。
pub const BAND_CACHE_BYTES_MAX: usize = BAND_CACHE_HEAP - BAND_CACHE_RESERVE;
/// 系统面 surface_id marker（wire SUBMIT 既有 u32 域的本地语义分档，非
/// 协议号——launcher 全提交带系统带视觉）。批B 过渡语义：SysFace 档不裁
/// + seed 带缓存；0xFFFF 值域退役归批C（launcher 切 wid 提交后）。
pub const SYS_SURFACE_ID: u32 = 0xFFFF;
/// 系统墨面 surface_id marker（带区两层合成——系统栏与安全区规范 v1.0 第四节）：
/// 启动器把状态栏与导航带的符号层出成**透明底墨面**经本值提交。墨面与 fb
/// 同几何同行距，每像素字节 3 = 覆盖率 0..=255（低三字节不用）；不是可直写
/// fb 的像素帧——guest 侧只把覆盖率写进所在 `two_layer` 带槽的 `mask`，再
/// 用缓存的应用底层重合成（[`compose_row_u32`]）。与 [`SYS_SURFACE_ID`] 同为
/// wire SUBMIT u32 值域的本地语义分档、非协议号，判在 wid 查表之前。
pub const INK_SURFACE_ID: u32 = 0xFFFE;

/// 浅墨（深色带底上的系统符号色）：启动器现状时钟/图标色 240,240,244。
pub const INK_LIGHT_RGB: [u8; 3] = [240, 240, 244];
/// 深墨（浅色带底上的系统符号色）：启动器现状 26,26,30。
pub const INK_DARK_RGB: [u8; 3] = [26, 26, 30];

/// 墨色三元组按 fb 像素格式打包成 `ink_px`（[`compose_row_u32`] 的入参——
/// 字节 3 恒 0：`PixelFormat::pack` 只落三个内容字节）。字节 3 的这一约束
/// 由宿主测试钉（`ink_px_byte3_is_zero`）。
pub fn pack_ink_px(rgb: [u8; 3], fmt: PixelFormat) -> u32 {
    fmt.pack(rgb[0], rgb[1], rgb[2])
}

/// 墨色位（`gp::wm_win_ink` 位序）选三元组：对应位为 1 = 深墨、0 = 浅墨。
/// `dark` = [`gp::WM_BAR_F_STATUS_DARK_INK`] / [`gp::WM_BAR_F_NAV_DARK_INK`]。
pub fn ink_rgb_for(dark: bool) -> [u8; 3] {
    if dark { INK_DARK_RGB } else { INK_LIGHT_RGB }
}

/// surface 分类产物（SPEC-batchB §1 语义表——blit 面「裁剪 / 带缓存写入 /
/// 带重放」三档语义的单源裁决；快照为本地状态，分类零 RPC）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SurfaceClass {
    /// surface_id==[`SYS_SURFACE_ID`]（launcher 全提交）——减可见应用窗与服务
    /// 窗（带行恒归启动器，见 [`plan_targets`]）、写带缓存（裁后集∩带.rect，
    /// 从 bounce 抄录）、不重放。
    SysFace,
    /// surface_id==[`INK_SURFACE_ID`]（启动器提交的带区符号墨面）——与 fb 同
    /// 几何同行距、字节 3 = 覆盖率。guest 侧按 damage∩`two_layer` 带把覆盖率
    /// 写进该槽 `mask` 并重合成（[`compose_row_u32`]）；槽底层未就绪时只存墨
    /// 不上屏。不经 [`plan_targets`]（误入即空集——墨面字节不是像素，绝不直写
    /// fb）；不做七点抽样（没有可对拍的东西）；看表（带集与前台墨色都来自
    /// 快照，受表新鲜度门约束）。
    SysInk,
    /// guest 内部 hdi COMMIT refresh 面（槽内容属任意应用）——不裁、不写
    /// 带缓存（防 P5 槽污染）、不重放；仅由内部调用点显式传入，
    /// [`classify_surface`] 永不返回本值。
    InternalRefresh,
    /// surface_id==0（无窗的兼容档提交）——保守保护带：Y 裁带（现网兼容档原样
    /// 保留）、再减可见 SYSTEM/SERVICE 窗、不缓存、重放（对裁后集，带窗已
    /// 在遮挡集里 → 恒零写，第二道防线）。
    AppCompat,
    /// wid∈快照 ∧ vis ∧ layer∈{SYSTEM,SERVICE}——裁到自窗、写该窗带槽、不重放
    /// （带帧自缓存自呈现）。
    WinBand,
    /// wid∈快照 ∧ vis ∧ layer==APP——裁到自窗、减叠序在其上的窗与导航带、
    /// 不缓存、重放（同兼容档，第二道防线）。
    WinApp,
    /// wid∈快照 ∧ !vis——空 targets 呈现（blit 面=空集恒 pass，token/
    /// credits/held 记账照常、正常 8B ack）。
    Hidden,
    /// surface_id∉{0,[`SYS_SURFACE_ID`]} ∧ wid 不在快照（契约 C6：不上屏）。
    /// 表是「通知到了再异步拉」的快照，新窗首帧可能先于新鲜表到达——guest
    /// 侧对这一档有帽暂缓（表新鲜后重分类；帽到仍不在表 = 按 hidden 呈现；
    /// wm 面未接入时按 AppCompat 兼容档，见 guest `classify_now`）。
    Unknown,
}

/// wire surface_id → 分类。0xFFFF / 0xFFFE 两档先于 wid 查表（id 恰落在两档
/// 值的窗不冒领系统面或墨面）；wid 不在快照 → [`SurfaceClass::Unknown`]（C6，
/// 暂缓与回退归 guest 侧）。count 为快照有效前缀长。
pub fn classify_surface(surface_id: u32, entries: &[gp::WmEntry], count: usize) -> SurfaceClass {
    if surface_id == SYS_SURFACE_ID {
        return SurfaceClass::SysFace;
    }
    if surface_id == INK_SURFACE_ID {
        return SurfaceClass::SysInk;
    }
    if surface_id == 0 {
        return SurfaceClass::AppCompat;
    }
    for e in entries.iter().take(count.min(entries.len())) {
        if e.id as u32 != surface_id {
            continue;
        }
        if e.flags & gp::WM_WIN_F_VISIBLE == 0 {
            return SurfaceClass::Hidden;
        }
        return match e.layer {
            gp::WM_LAYER_SYSTEM | gp::WM_LAYER_SERVICE => SurfaceClass::WinBand,
            _ => SurfaceClass::WinApp, // APP 层；未知层值 wire 已双侧执法，防御档按窗呈现
        };
    }
    SurfaceClass::Unknown
}

/// 按遮挡集裁的帧要不要扣住等表（契约 S10 的纯函数核，第二轮后半 PR-1）：显示服务拿遮挡集裁任何一帧的时候，
/// 手里的表不得旧于该帧入队之前 wmd 已经发布的表。窗表快照是「通知到了再异步拉」的，「表可能滞后」=
/// 已排到 Table 通知还没发拉表（`dirty`）、拉表在途（`inflight`）、或通知已进通道而本轮 wm 排水还没走到
/// （`grace`）——任一成立且这一帧的分类要看表（SysFace/WinBand/WinApp/AppCompat 的遮挡集、Unknown 的 wid
/// 查表）就扣住：帧照常收下、token 照常应答，只把呈现推迟到表新鲜（帽见 [`AwaitVerdict::TakeCap`]）。
/// `grace` 只有 `tick_latch` 传（C6 暂缓帧入途后的第一轮排水之前）；入途拍 `submit` 恒传 false——入途拍
/// 之前服务环刚排过 wm、收到 SUBMIT 后又排过一遍（guest `poll_present`），通道里在该帧入队前已到的通知
/// 都已排到、由 dirty/inflight 表达，不存在「在通道里还没排到」的那一拍。
/// 不变量第二条（补刀轮）：**拉表请求须先于 token 应答发出**——再排到 Table 通知的同一拍就发 TABLE_GET
/// （guest `poll_present` 里的 `wm_pull`）。只排水不发拉表的话，答完 token 到回环顶之间显示服务一旦被
/// 抢占，客户端紧随 token 的 FRAME_CALLBACK 经 wmd 中继先到并占住它，wmd 排不到 TABLE_GET：扣住的帧
/// 等表就是等 wmd、wmd 在等这一帧，互等到帽、拿旧表呈现。拉表请求先发，wmd 每轮顶先答表再中继。
/// 不扣的情形：wm 面未接入（没有表就没有遮挡集）；Hidden 空集与 InternalRefresh 不看表。
pub fn table_lagging(dirty: bool, inflight: bool, grace: bool) -> bool {
    dirty || inflight || grace
}

/// 暂缓帧每一拍的裁决（纯函数，guest `tick_latch` 的唯一判据）。`in_table` = 按**此刻**快照查 wid 在不在表
/// （[`classify_surface`] 非 [`SurfaceClass::Unknown`]）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AwaitVerdict {
    /// 表可能滞后且帽未到：续等（表应答到达由等待集叫醒；步长只是兜底）。
    Hold,
    /// 表新鲜、wid 在表：按表分类、按原目标拍呈现（被门扣住的帧也走这里——入途拍记下的分类此刻再查一次）。
    TakeTable,
    /// 帽到、wid 在表：手里的表就是能拿到的最新表——按它呈现（wmd 不应答时的保险，loud）。
    TakeCap,
    /// 表新鲜、wid 不在表：快照就是真相、窗不存在——当场按 Hidden 空集呈现（契约 C6）。
    GoneFresh,
    /// 帽到、wid 仍不在表：当场按 Hidden 空集呈现（同上，帽到形）。
    GoneCap,
}

/// 暂缓帧裁决表（见 [`AwaitVerdict`]）：滞后且未到帽 → 续等；否则按「wid 在不在表 × 帽到没到」四格。
pub fn await_verdict(lagging: bool, cap_hit: bool, in_table: bool) -> AwaitVerdict {
    if lagging && !cap_hit {
        return AwaitVerdict::Hold;
    }
    match (in_table, cap_hit) {
        (true, false) => AwaitVerdict::TakeTable,
        (true, true) => AwaitVerdict::TakeCap,
        (false, false) => AwaitVerdict::GoneFresh,
        (false, true) => AwaitVerdict::GoneCap,
    }
}

/// 入途拍的分类看不看表（契约 S10：看的才受表新鲜度门约束）。SysInk 也要看表
/// （带集与前台墨色来自快照）；Hidden 空集与 InternalRefresh 不看表。
pub fn class_reads_table(class: SurfaceClass) -> bool {
    matches!(
        class,
        SurfaceClass::SysFace
            | SurfaceClass::SysInk
            | SurfaceClass::WinBand
            | SurfaceClass::WinApp
            | SurfaceClass::AppCompat
    )
}

/// 裁剪输出矩形帽（一次提交的 blit 目标集上限；越帽丢片不越界——丢的是
/// 本帧自己的一片，绝不让被遮方多写一像素）。
pub const CLIP_OUT_MAX: usize = 32;

/// 启动器自窗对（[`desktop_self`] 产物）：(状态栏 SYSTEM 窗表项下标, 桌面
/// APP 窗表项下标)。
pub type DeskSelf = (Option<usize>, Option<usize>);

/// 快照里有没有桌面旗标（[`gp::WM_WIN_F_DESKTOP`]——桌面壳经 `WM_ROLE_SHELL`
/// 角色通道建的窗在快照里带这一位，wmd 置位、CREATE 不能自封）。有 = 这张表
/// 来自认这一位的 wmd，桌面自窗按旗标认（[`desktop_self`] 第一路）；没有 =
/// 老 wmd（或桌面壳还没建窗），退回几何启发式（第二路，guest 侧在启发式认出
/// 状态栏时 loud 一次——开机那一拍桌面壳还没建窗、表里既没有旗标也没有可认
/// 的状态栏，不响）。
pub fn desktop_flag_present(entries: &[gp::WmEntry], count: usize) -> bool {
    entries.iter().take(count.min(entries.len())).any(|e| e.flags & gp::WM_WIN_F_DESKTOP != 0)
}

/// 按旗标认桌面自窗对：表序里第一条带旗标的 SYSTEM 层项 = 状态栏自窗，第一条
/// 带旗标的 APP 层项 = 桌面自窗。桌面壳的其它带旗标窗（导航带窗——SYSTEM
/// 层）不占这两槽；遮挡判定对不在 SERVICE 层的带旗标窗一律按「桌面壳自窗」
/// 处置，不靠下标（SERVICE 层的带旗标窗是桌面壳的独立画面，仍按服务窗挡）。
fn desktop_self_by_flag(entries: &[gp::WmEntry], n: usize) -> DeskSelf {
    let flagged = |e: &gp::WmEntry| e.flags & gp::WM_WIN_F_DESKTOP != 0;
    let status = entries
        .iter()
        .take(n)
        .enumerate()
        .find(|(_, e)| flagged(e) && e.layer == gp::WM_LAYER_SYSTEM)
        .map(|(i, _)| i);
    let desk = entries
        .iter()
        .take(n)
        .enumerate()
        .find(|(_, e)| flagged(e) && e.layer == gp::WM_LAYER_APP)
        .map(|(i, _)| i);
    (status, desk)
}

/// 认启动器自窗对。第一路（现役）：快照里有桌面旗标就按旗标认
/// （[`desktop_self_by_flag`]）。第二路（回退，老 wmd 没有旗标时才走）：几何
/// 启发式 [`desktop_self_heuristic`]——窗表项没有属主域，判别只看得到 id/parent/
/// group/layer/z/flags/几何；表序 = 建窗序（wmd 摘窗是前移补位，幸存项相对序
/// 不变）：启动器先建状态栏 SYSTEM 窗再建桌面 APP 窗，两条紧邻。
///
/// 启发式的失效面（旗标路不受这些影响）：①别的进程的建窗恰好插在这两条之间 →
/// 桌面 None——此后桌面自窗按普通 APP 窗进 SysFace 遮挡集，启动器整帧被裁到
/// 只剩带行，**桌面画不出来**（不盖应用，但桌面没了；guest 侧对这一态 loud
/// 一次）；②启动器没建状态栏窗或几何不是整宽顶条（整对 None，同①的后果）；
/// ③表序不再是建窗序（wmd 改序即失效）；④非桌面壳的窗恰好长成「整宽顶条
/// SYSTEM 窗 + 紧随 APP 项」被误认。取舍：回退路径留着（同一镜像里 wmd 与
/// guifbd 总是同批落线，老 wmd 只在混布时出现），不再加新的启发式判据。
pub fn desktop_self(entries: &[gp::WmEntry], count: usize, fb_w: u32) -> DeskSelf {
    let n = count.min(entries.len());
    if desktop_flag_present(entries, n) {
        desktop_self_by_flag(entries, n)
    } else {
        desktop_self_heuristic(entries, n, fb_w)
    }
}

/// 几何启发式（[`desktop_self`] 的回退路）：表序里第一条「顶条形」SYSTEM 窗
/// （x==0 ∧ y==0 ∧ w==fb_w ∧ 0<h）= 状态栏自窗；紧随其后（下标 +1）的 APP 层
/// 表项 = 桌面自窗。
pub fn desktop_self_heuristic(entries: &[gp::WmEntry], count: usize, fb_w: u32) -> DeskSelf {
    let n = count.min(entries.len());
    for i in 0..n {
        let e = &entries[i];
        if e.layer == gp::WM_LAYER_SYSTEM && e.x == 0 && e.y == 0 && e.w as u32 == fb_w && e.h > 0 {
            let desk = (i + 1 < n && entries[i + 1].layer == gp::WM_LAYER_APP).then_some(i + 1);
            return (Some(i), desk);
        }
    }
    (None, None)
}

/// 「有应用在前台」的真值（契约 C3；与 `gp::wm_foreground_app` 同口径：可见、APP 层、
/// 不带桌面旗标、有效几何非空——协议单源自 SV-7 起也查有效几何，两边只差下面的回退路）：
/// 可见 ∧ APP 层 ∧ 不带桌面旗标 ∧ 有效几何非空的表项数。启动器、svcmgr 应只从这个量推前台，
/// 不各存一份。
///
/// 回 `None` = 真值未知——只在老 wmd 的回退路上出现：快照里没有桌面旗标、认不
/// 出桌面自窗（[`DeskSelf`] 的桌面项 `desk` 落空）而表里又有可见 APP 窗——此时
/// 分不清那是桌面还是应用，调用方必须按「未知」处置，不许当成 0（会把前台应用
/// 当没有）也不许把桌面算进前台。`wm_foreground_app` 在同样的表上照常给答案
/// （它只按旗标排除、没有「认不出」这一态）——两处的差别只在回退路。表里没有
/// 任何可见 APP 窗时无论认不认得出桌面都是 `Some(0)`。快照里有桌面旗标时恒
/// `Some`（桌面自窗按旗标排除，`desk` 不再参与）。
pub fn fg_app_count(entries: &[gp::WmEntry], count: usize, desk: Option<usize>) -> Option<usize> {
    let mut visible_app = 0usize;
    let mut n = 0usize;
    let flagged = desktop_flag_present(entries, count);
    for (i, e) in entries.iter().take(count.min(entries.len())).enumerate() {
        if e.layer != gp::WM_LAYER_APP || e.flags & gp::WM_WIN_F_VISIBLE == 0 || e.w == 0 || e.h == 0 {
            continue;
        }
        visible_app += 1;
        let is_desk = e.flags & gp::WM_WIN_F_DESKTOP != 0 || (!flagged && Some(i) == desk);
        if !is_desk {
            n += 1;
        }
    }
    if !flagged && desk.is_none() && visible_app > 0 { None } else { Some(n) }
}

/// 提交主体在叠序里的位置（[`occluders_above`] 的问法）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OcclSubject {
    /// 启动器系统面（surface_id==[`SYS_SURFACE_ID`]）：自窗对之下无物；其上
    /// = 除自窗对以外的一切可见窗。
    SysFace,
    /// 兼容档（surface_id==0）：位于 APP 层顶、系统与服务层之下；其上 =
    /// 全部可见 SYSTEM/SERVICE 窗。
    Compat,
    /// 带窗提交（wid 在表）：下标 = 表项下标。
    Win(usize),
}

/// 叠序「e 在 s 之上」判定（显示面单源；输入面 `wm_hit_test` 的选举序是
/// layer 降序 → z 降序 → 表序靠前）：layer 降序 → z 降序 → 同层同 z 时聚焦
/// 者在上（显示面比输入面多这一条：wmd 建窗即聚焦，新窗必须压在旧窗之上）
/// → 同层同 z 同焦态时表序靠前（与输入面平局裁决一致）。桌面自窗不在此
/// 判定之内——它恒在 APP 层底（由调用方剔除）。
fn win_above(e: &gp::WmEntry, ei: usize, s: &gp::WmEntry, si: usize) -> bool {
    if e.layer != s.layer {
        return e.layer > s.layer;
    }
    if e.z != s.z {
        return e.z > s.z;
    }
    let ef = e.flags & gp::WM_WIN_F_FOCUSED != 0;
    let sf = s.flags & gp::WM_WIN_F_FOCUSED != 0;
    if ef != sf {
        return ef;
    }
    ei < si
}

/// 窗有效几何 ∩ fb（空集 → None）。
fn entry_rect_in_fb(e: &gp::WmEntry, fb_w: u32, fb_h: u32) -> Option<gp::Rect> {
    let x0 = e.x as u32;
    let y0 = e.y as u32;
    let x1 = ((e.x as u64 + e.w as u64).min(fb_w as u64)) as u32;
    let y1 = ((e.y as u64 + e.h as u64).min(fb_h as u64)) as u32;
    if x0 >= fb_w || y0 >= fb_h || x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(gp::Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

/// SysFace 主体的遮挡判定（单一来源——[`occluders_above`] 与
/// [`plan_targets`] 共用）：`Some(true)` = 可见 APP 窗（启动器整帧盖不住它，
/// 但它盖不住带行——[`plan_targets`] 先把它减去带集）；`Some(false)` = 可见
/// SERVICE 窗（层在系统壳之上，原样挡，含带行）；`None` = 不挡（桌面壳自窗
/// ——不在 SERVICE 层、带桌面旗标的一律不算：状态栏、桌面、导航带这些启动器
/// 整帧自己画的块；SERVICE 层的带旗标窗是桌面壳的独立画面（输入法一类），
/// 照 SERVICE 窗的规矩挡。状态栏自窗与桌面自窗下标只在老 wmd 的回退路上
/// 才需要；SYSTEM 层；隐藏窗）。`i` 为 e 的表项下标。
fn sysface_occluder(
    e: &gp::WmEntry,
    i: usize,
    status: Option<usize>,
    desk: Option<usize>,
) -> Option<bool> {
    if e.flags & gp::WM_WIN_F_VISIBLE == 0 || Some(i) == status || Some(i) == desk {
        return None;
    }
    if e.flags & gp::WM_WIN_F_DESKTOP != 0 && e.layer != gp::WM_LAYER_SERVICE {
        return None;
    }
    match e.layer {
        gp::WM_LAYER_APP => Some(true),
        gp::WM_LAYER_SERVICE => Some(false),
        _ => None,
    }
}

/// 遮挡集（契约 C2 的纯函数核）：给提交主体，列出「在它之上且可见的窗」
/// 的有效几何（已裁回 fb 界，空集不列）。规则：
///
/// - [`OcclSubject::SysFace`]：除桌面壳自窗（不在 SERVICE 层、带桌面旗标的窗；
///   老 wmd 无旗标时 = 自窗对：状态栏 SYSTEM 窗 + 桌面 APP 窗）以外的可见 APP
///   窗与可见 SERVICE 窗；SYSTEM 层不列（启动器自己就是系统壳，状态栏像素由
///   它的整帧画）。注意本函数给的是**整窗几何**；带行不受 APP 窗遮挡的那一条
///   由 [`plan_targets`] 落实（它先把 APP 窗减去带集再进差集）。
/// - [`OcclSubject::Compat`]：全部可见 SYSTEM/SERVICE 窗。
/// - [`OcclSubject::Win`](i)：表项 i 之外、按 [`win_above`] 在其上的可见窗
///   （桌面自窗——带桌面旗标的 APP 层窗——恒不挡 APP 层窗）；主体是 APP 层时
///   再加导航带常量矩形 `nav_band`（调用方按 band 几何给，Some 即列）。
///   **铺到边主体**（表项带 [`gp::WM_WIN_F_EDGE_TO_EDGE`]）两处放宽：像素画到
///   系统带下面、符号墨由两层合成叠上去——不再追加 `nav_band`，并跳过启动器
///   的系统栏窗（SYSTEM 层 ∧ 带桌面旗标：状态栏、导航带、顶栏全宽形）；SERVICE
///   层窗（软键盘该盖带就盖）与叠序在其上的其它窗（含不带旗标的 SYSTEM 窗）
///   照旧算遮挡。不带旗的主体逐字节不变。
///
/// 越帽（表项全在界内且全在其上时 ≤ WM_WINDOWS_MAX + 1）不截断不越界：
/// out 容量恒 = 表帽 + 1。
pub fn occluders_above(
    entries: &[gp::WmEntry],
    count: usize,
    subject: OcclSubject,
    fb_w: u32,
    fb_h: u32,
    nav_band: Option<gp::Rect>,
    out: &mut [gp::Rect; gp::WM_WINDOWS_MAX + 1],
) -> usize {
    let n = count.min(entries.len());
    let (status, desk) = desktop_self(entries, n, fb_w);
    let mut k = 0usize;
    let mut push = |r: Option<gp::Rect>| {
        if let Some(r) = r {
            if k < out.len() {
                out[k] = r;
                k += 1;
            }
        }
    };
    match subject {
        OcclSubject::SysFace => {
            for (i, e) in entries.iter().take(n).enumerate() {
                if sysface_occluder(e, i, status, desk).is_some() {
                    push(entry_rect_in_fb(e, fb_w, fb_h));
                }
            }
        }
        OcclSubject::Compat => {
            for e in entries.iter().take(n) {
                if e.flags & gp::WM_WIN_F_VISIBLE == 0 {
                    continue;
                }
                if e.layer == gp::WM_LAYER_SYSTEM || e.layer == gp::WM_LAYER_SERVICE {
                    push(entry_rect_in_fb(e, fb_w, fb_h));
                }
            }
        }
        OcclSubject::Win(si) => {
            if si >= n {
                return 0;
            }
            let s = &entries[si];
            let e2e = gp::wm_win_edge_to_edge(s);
            for (i, e) in entries.iter().take(n).enumerate() {
                if i == si || e.flags & gp::WM_WIN_F_VISIBLE == 0 {
                    continue;
                }
                // 桌面自窗恒在 APP 层底：带桌面旗标的 APP 层窗，或（回退路）启发式认出的桌面项。
                let is_desk = e.flags & gp::WM_WIN_F_DESKTOP != 0 || Some(i) == desk;
                if is_desk && s.layer == gp::WM_LAYER_APP && e.layer == gp::WM_LAYER_APP {
                    continue;
                }
                // 铺到边主体：启动器的系统栏窗（SYSTEM 层 ∧ 带桌面旗标）不挡——带行像素
                // 归应用画，符号墨按覆盖率叠在应用像素之上（guest 两层合成）。
                if e2e && e.layer == gp::WM_LAYER_SYSTEM && e.flags & gp::WM_WIN_F_DESKTOP != 0 {
                    continue;
                }
                if win_above(e, i, s, si) {
                    push(entry_rect_in_fb(e, fb_w, fb_h));
                }
            }
            if s.layer == gp::WM_LAYER_APP && !e2e {
                push(nav_band);
            }
        }
    }
    k
}

/// 矩形差集（契约 C2/C6 的裁剪核）：每个 src 矩形先裁回 fb 界，再依次减去
/// 全部 occ 矩形（四条剩余带：上、下、左、右），片写进 out。返回 (写出片
/// 数, 越帽位)：片数 ≥ out.len() 时余片丢弃并置位——丢的是本帧自己的一片
/// （宁可这一帧少画，不让被遮方多写一像素）。单矩形工作集帽
/// [`CLIP_OUT_MAX`]，同律。
///
/// 片的重叠：同一个 src 矩形减出来的片互不重叠；多个 src 矩形彼此重叠时
/// 各自的片可重叠（同一 VMO 重写同一像素是幂等的，功能无害）。
pub fn rects_minus(
    src: &[gp::Rect],
    occ: &[gp::Rect],
    fb_w: u32,
    fb_h: u32,
    out: &mut [gp::Rect],
) -> (usize, bool) {
    let mut written = 0usize;
    let mut overflow = false;
    let mut pieces = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; CLIP_OUT_MAX];
    let mut next = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; CLIP_OUT_MAX];
    for &s in src {
        // 界内交域（u64 和防溢出）。
        let x0 = s.x.min(fb_w);
        let y0 = s.y.min(fb_h);
        let x1 = ((s.x as u64 + s.w as u64).min(fb_w as u64)) as u32;
        let y1 = ((s.y as u64 + s.h as u64).min(fb_h as u64)) as u32;
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let mut np = 1usize;
        pieces[0] = gp::Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
        for &o in occ {
            let mut nn = 0usize;
            let mut dropped = false;
            for p in pieces.iter().take(np) {
                let (px0, py0) = (p.x as u64, p.y as u64);
                let (px1, py1) = (px0 + p.w as u64, py0 + p.h as u64);
                let ix0 = px0.max(o.x as u64);
                let iy0 = py0.max(o.y as u64);
                let ix1 = px1.min(o.x as u64 + o.w as u64);
                let iy1 = py1.min(o.y as u64 + o.h as u64);
                if ix1 <= ix0 || iy1 <= iy0 {
                    if nn < next.len() {
                        next[nn] = *p;
                        nn += 1;
                    } else {
                        dropped = true;
                    }
                    continue;
                }
                let mut band = |x: u64, y: u64, w: u64, h: u64| {
                    if w > 0 && h > 0 {
                        if nn < next.len() {
                            next[nn] = gp::Rect { x: x as u32, y: y as u32, w: w as u32, h: h as u32 };
                            nn += 1;
                        } else {
                            dropped = true;
                        }
                    }
                };
                band(px0, py0, px1 - px0, iy0 - py0); // 上带
                band(px0, iy1, px1 - px0, py1 - iy1); // 下带
                band(px0, iy0, ix0 - px0, iy1 - iy0); // 左带
                band(ix1, iy0, px1 - ix1, iy1 - iy0); // 右带
            }
            if dropped {
                overflow = true;
            }
            pieces[..nn].copy_from_slice(&next[..nn]);
            np = nn;
            if np == 0 {
                break;
            }
        }
        for p in pieces.iter().take(np) {
            if written >= out.len() {
                overflow = true;
                break;
            }
            out[written] = *p;
            written += 1;
        }
    }
    (written, overflow)
}

/// 点是否落在前 n 个矩形任一之内（抽样仪表的「带内点」标注——带内点照比
/// 不跳，本判定只给诊断行数「比过的点里有几个在带内」）。
pub fn point_in_any(rects: &[gp::Rect], n: usize, x: u32, y: u32) -> bool {
    let (px, py) = (x as u64, y as u64);
    rects.iter().take(n.min(rects.len())).any(|r| {
        px >= r.x as u64
            && px < r.x as u64 + r.w as u64
            && py >= r.y as u64
            && py < r.y as u64 + r.h as u64
    })
}

// —— 目标集推导（契约 C2/C6 提交面的单源；guest `blit_and_sample` 只调它）——

/// 遮挡缓冲帽（[`plan_targets`] 进入差集的遮挡片数上限）：SysFace 主体的
/// 每个可见 APP 窗先减带集再进来，片数可多于表项数。
pub const OCC_BUF_MAX: usize = CLIP_OUT_MAX;
/// 单个 APP 窗减带集的片帽：现网带集是 ≤ [`BAND_SLOTS`] 条整宽横条，减完
/// 至多多出带数片；越帽（几何病态）时该窗改用整窗矩形——启动器那一帧少画
/// 带行，但绝不让它画到应用窗上。
pub const OCC_PIECES_MAX: usize = 16;

/// [`plan_targets`] 的工作区（定容；调用方持有——guest 侧放栈上一次，单测
/// 放局部）。
#[derive(Clone, Copy)]
pub struct ClipScratch {
    /// ① 段产物：兼容档 Y 裁带后的 targets（非兼容档 = 原样拷入）。
    pub stage1: [gp::Rect; gp::DAMAGE_MAX + 1],
    /// ② 段产物：带窗提交裁到自窗后的片。
    pub stage2: [gp::Rect; gp::DAMAGE_MAX + 1],
    /// [`occluders_above`] 的原始遮挡矩形。
    pub raw: [gp::Rect; gp::WM_WINDOWS_MAX + 1],
    /// 进差集的遮挡片（SysFace：APP 窗已减带集）。
    pub occ: [gp::Rect; OCC_BUF_MAX],
    /// 单个 APP 窗减带集的工作片。
    pub pieces: [gp::Rect; OCC_PIECES_MAX],
}

impl ClipScratch {
    pub const fn new() -> Self {
        ClipScratch {
            stage1: [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::DAMAGE_MAX + 1],
            stage2: [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::DAMAGE_MAX + 1],
            raw: [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::WM_WINDOWS_MAX + 1],
            occ: [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; OCC_BUF_MAX],
            pieces: [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; OCC_PIECES_MAX],
        }
    }
}

impl Default for ClipScratch {
    fn default() -> Self {
        Self::new()
    }
}

/// [`plan_targets`] 产物（几何在调用方的 out 里，这里只带计数与裁决）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetPlan {
    /// 呈现拍生效的分类：带窗帧在呈现拍复查时自窗已摘或已隐藏 → `Hidden`
    /// （契约 C6：看不见的帧不上屏）。
    pub class: SurfaceClass,
    /// 自窗表项下标（带窗帧且自窗在表可见）。
    pub own: Option<usize>,
    /// 进差集的遮挡片数。
    pub occ_n: usize,
    /// 首遮挡片（诊断行）。
    pub occ0: gp::Rect,
    /// 裁后片数（out[..final_n]）。
    pub final_n: usize,
    /// 越帽位（rects_minus 律：丢本帧自己的片）。
    pub overflow: bool,
}

/// 兼容档 Y 裁带（几何单源 `band_geometry`——wm 面未接入时的唯一保护）：
/// 每条 rect 的 y 夹到 [band_top, fb_h − band_bot)，全在带内的丢弃。返回
/// 写出片数。
fn yclip_compat(targets: &[gp::Rect], band_top: usize, band_bot: usize, fb_h: u32, out: &mut [gp::Rect]) -> usize {
    let mut n = 0usize;
    let y_lo = band_top.min(fb_h as usize);
    let y_hi = (fb_h as usize).saturating_sub(band_bot).max(y_lo);
    for r in targets {
        let mut y0 = r.y as usize;
        let mut y1 = (r.y as u64 + r.h as u64).min(fb_h as u64) as usize;
        if y1 <= y0 {
            continue;
        }
        y0 = y0.max(y_lo);
        y1 = y1.min(y_hi);
        if y1 <= y0 || n >= out.len() {
            continue; // rect 全在带内 = 空集跳过
        }
        out[n] = gp::Rect { x: r.x, y: y0 as u32, w: r.w, h: (y1 - y0) as u32 };
        n += 1;
    }
    n
}

/// 矩形集逐条与 `own` 求交（空片不写）。
fn intersect_all(src: &[gp::Rect], own: gp::Rect, out: &mut [gp::Rect]) -> usize {
    let mut n = 0usize;
    for r in src {
        let x0 = (r.x as u64).max(own.x as u64);
        let y0 = (r.y as u64).max(own.y as u64);
        let x1 = (r.x as u64 + r.w as u64).min(own.x as u64 + own.w as u64);
        let y1 = (r.y as u64 + r.h as u64).min(own.y as u64 + own.h as u64);
        if x1 <= x0 || y1 <= y0 || n >= out.len() {
            continue;
        }
        out[n] = gp::Rect { x: x0 as u32, y: y0 as u32, w: (x1 - x0) as u32, h: (y1 - y0) as u32 };
        n += 1;
    }
    n
}

/// 目标集推导（契约 C2/C6 提交面的单源）：给一次提交的分类、surface_id、
/// 原始 targets 与**呈现拍**的窗表快照，算出真正写 fb 的矩形集
/// `out[..final_n]`。四段：
///
/// ① 兼容档先 Y 裁带（常量 `band_geometry`；wm 面未接入时的唯一保护，接入
///    后被真表里的状态栏窗盖过）；
/// ② 带窗提交按**当前**快照复查自窗并裁到自窗有效几何之内（带窗的提交只画
///    自己的窗）。复查是契约 C6 的竞态 closure：分类冻结在入途拍，但窗可在
///    入途拍与呈现拍之间被摘或被隐藏——那时查不到可见自窗，整帧按 `Hidden`
///    空集呈现，而不是拿原始 damage（可为整屏）不裁上屏；
/// ③ 减遮挡集（`occluders_above`「在它之上且可见的窗」：SysFace 被可见应用
///    窗与服务窗裁——启动器整帧盖不住应用；Compat 被系统/服务层窗裁；带窗
///    提交被叠序在其上的窗裁，APP 层主体再减导航带常量）。
///    **带行归属**：SysFace 主体的 APP 窗遮挡先减去当前带集 `bands`——状态栏
///    与导航带行恒归启动器写（契约 C2「状态栏与导航带照旧压在最上」），应用
///    窗没带 `AVOID_SYS` 盖到带行时启动器仍刷得动时钟；SERVICE 窗不减（层在
///    系统壳之上，软键盘该盖导航带就盖）。**带 [`gp::WM_WIN_F_EDGE_TO_EDGE`]
///    的 APP 窗不减带集、用整窗矩形**（它的有效矩形 = 整屏）：前台是铺到边应用
///    时带行像素归应用画、符号走墨面两层合成，启动器的旧带内帧整条不落；
/// ④ Hidden/Unknown 空集；InternalRefresh（P5 COMMIT 面）不裁（旧语义，只裁
///    回 fb 界）；SysInk 空集（墨面字节不是像素——绝不直写 fb，guest 侧另有
///    专门路径）。
///
/// `band_top`/`band_bot` 是 `band_geometry` 的两带高；`bands` 是当前带集全部
/// 槽的矩形（窗口带与 fallback 带都算）。out 的长度就是裁后片帽（越帽律见
/// [`rects_minus`]）。
pub fn plan_targets(
    class: SurfaceClass,
    surface_id: u32,
    targets: &[gp::Rect],
    entries: &[gp::WmEntry],
    count: usize,
    fb_w: u32,
    fb_h: u32,
    band_top: usize,
    band_bot: usize,
    bands: &[gp::Rect],
    sc: &mut ClipScratch,
    out: &mut [gp::Rect],
) -> TargetPlan {
    let mut plan = TargetPlan {
        class,
        own: None,
        occ_n: 0,
        occ0: gp::Rect { x: 0, y: 0, w: 0, h: 0 },
        final_n: 0,
        overflow: false,
    };
    if matches!(class, SurfaceClass::Hidden | SurfaceClass::Unknown | SurfaceClass::SysInk) {
        return plan;
    }
    // ① 兼容档 Y 裁带；其余档原样拷入（最多 DAMAGE_MAX + 1 条）。
    let stage1_n = if class == SurfaceClass::AppCompat {
        yclip_compat(targets, band_top, band_bot, fb_h, &mut sc.stage1)
    } else {
        let n = targets.len().min(sc.stage1.len());
        sc.stage1[..n].copy_from_slice(&targets[..n]);
        n
    };
    // ② 带窗提交：呈现拍复查自窗（契约 C6 竞态 closure）。
    let is_win = matches!(class, SurfaceClass::WinApp | SurfaceClass::WinBand);
    let stage2_n;
    if is_win {
        let now = classify_surface(surface_id, entries, count);
        let found = match now {
            SurfaceClass::WinApp | SurfaceClass::WinBand => entries
                .iter()
                .take(count.min(entries.len()))
                .enumerate()
                .find(|(_, e)| e.id as u32 == surface_id),
            _ => None, // 自窗已摘（Unknown）或已隐藏（Hidden）→ 不上屏
        };
        match found {
            Some((i, e)) => {
                plan.own = Some(i);
                plan.class = now;
                stage2_n = intersect_all(
                    &sc.stage1[..stage1_n],
                    gp::Rect { x: e.x as u32, y: e.y as u32, w: e.w as u32, h: e.h as u32 },
                    &mut sc.stage2,
                );
            }
            None => {
                plan.class = SurfaceClass::Hidden;
                return plan;
            }
        }
    } else {
        stage2_n = stage1_n;
    }
    // ③ 遮挡集。
    let nav_h = band_bot.min(fb_h as usize) as u32;
    let nav_band = (nav_h > 0).then(|| gp::Rect { x: 0, y: fb_h - nav_h, w: fb_w, h: nav_h });
    let subject = match plan.class {
        SurfaceClass::SysFace => Some(OcclSubject::SysFace),
        SurfaceClass::AppCompat => Some(OcclSubject::Compat),
        SurfaceClass::WinApp | SurfaceClass::WinBand => plan.own.map(OcclSubject::Win),
        _ => None,
    };
    plan.occ_n = match subject {
        None => 0, // InternalRefresh 不裁
        Some(OcclSubject::SysFace) => {
            // 带行归属：不带铺到边旗的 APP 窗先减带集；带旗的 APP 窗与 SERVICE 窗用整窗
            // 矩形（前台是铺到边应用时带行像素归应用画、符号走墨面两层合成）。
            let n = count.min(entries.len());
            let (status, desk) = desktop_self(entries, n, fb_w);
            let mut k = 0usize;
            for (i, e) in entries.iter().take(n).enumerate() {
                let app = match sysface_occluder(e, i, status, desk) {
                    Some(app) => app,
                    None => continue,
                };
                let Some(r) = entry_rect_in_fb(e, fb_w, fb_h) else { continue };
                let pieces: &[gp::Rect] = if app && !gp::wm_win_edge_to_edge(e) {
                    let (pn, over) = rects_minus(&[r], bands, fb_w, fb_h, &mut sc.pieces);
                    if over { core::slice::from_ref(&r) } else { &sc.pieces[..pn] }
                } else {
                    core::slice::from_ref(&r)
                };
                if k + pieces.len() > sc.occ.len() {
                    // 余量不够：整窗矩形入集（少画不少遮）。
                    if k < sc.occ.len() {
                        sc.occ[k] = r;
                        k += 1;
                    }
                } else {
                    sc.occ[k..k + pieces.len()].copy_from_slice(pieces);
                    k += pieces.len();
                }
            }
            k
        }
        Some(s) => {
            let n = occluders_above(entries, count, s, fb_w, fb_h, nav_band, &mut sc.raw);
            sc.occ[..n].copy_from_slice(&sc.raw[..n]);
            n
        }
    };
    if plan.occ_n > 0 {
        plan.occ0 = sc.occ[0];
    }
    // 差集（InternalRefresh：occ 空 → 只裁回 fb 界）。
    let stage2: &[gp::Rect] =
        if is_win { &sc.stage2[..stage2_n] } else { &sc.stage1[..stage2_n] };
    let (n, over) = rects_minus(stage2, &sc.occ[..plan.occ_n], fb_w, fb_h, out);
    plan.final_n = n;
    plan.overflow = over;
    plan
}

/// 单带槽计划（[`plan_bands`] 产物——guest 侧缓存写入与重放的几何真值）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BandPlan {
    /// 带源层（WM_LAYER_SYSTEM/WM_LAYER_SERVICE；fallback 底带记 SYSTEM——
    /// 重放序随 SYSTEM 组）。
    pub layer: u8,
    /// 带矩形（fb 界内半开 [x,x+w)×[y,y+h)：窗口带 = 窗有效几何∩fb；fallback
    /// 带 = (0, fb_h−band_bot, fb_w, band_bot)）。
    pub rect: gp::Rect,
    /// true = 第 4 槽底常量 fallback 带（批C 底窗落成后自然被覆盖而退役）。
    pub fallback: bool,
}

/// 带集规划（纯函数）：快照序扫候选窗（vis ∧ layer∈{SYSTEM,SERVICE} ∧
/// rect∩fb≠∅），形态帽内（窗自身 h≤[`BAND_H_CAP`] ∧ w≤fb_w）依序占前
/// 3 槽；底常量带 (0, fb_h−band_bot, fb_w, band_bot) 与已选带零重叠时占
/// 第 4 槽 fallback（退化 band_bot——0 或 ≥fb_h——不建）。
///
/// warn（按候选序槽位，任一 true = guest 侧 loud 一次）：warn[i<3] = 快照
/// 序第 i 个候选因高/宽帽被拒；warn[3] = 候选序越 warn 数组（第 5+ 候选
/// 超帽）与窗口槽耗尽（超 3 带截断）的合并旗。返回（槽位数组、warn、
/// 选中带总数）。
pub fn plan_bands(
    entries: &[gp::WmEntry],
    count: usize,
    fb_w: u32,
    fb_h: u32,
    band_bot: u32,
) -> ([Option<BandPlan>; BAND_SLOTS], [bool; BAND_SLOTS], u8) {
    let mut bands: [Option<BandPlan>; BAND_SLOTS] = [None; BAND_SLOTS];
    let mut warn = [false; BAND_SLOTS];
    let mut n_win = 0usize; // 已占窗口带槽数（≤3——槽 3 恒归 fallback）
    let mut cand = 0usize; // 候选序（vis∧层∧∩fb 已成立者，快照序）
    for e in entries.iter().take(count.min(entries.len())) {
        if e.flags & gp::WM_WIN_F_VISIBLE == 0
            || (e.layer != gp::WM_LAYER_SYSTEM && e.layer != gp::WM_LAYER_SERVICE)
        {
            continue; // vis / 层过滤：隐藏窗与 APP 层不带化（非候选、零 warn）
        }
        // 窗有效几何∩fb（u64 和防溢出；WmEntry x/y/w/h 为 u16 无负值）。
        let x0 = e.x as u32;
        let y0 = e.y as u32;
        let x1 = ((e.x as u64 + e.w as u64).min(fb_w as u64)) as u32;
        let y1 = ((e.y as u64 + e.h as u64).min(fb_h as u64)) as u32;
        if x0 >= fb_w || y0 >= fb_h || x1 <= x0 || y1 <= y0 {
            continue; // rect∩fb 空集：全界外窗不带化（非候选、零 warn）
        }
        // 候选成立——形态帽按窗自身 w/h 执法（非裁后值：帽的是窗不是交域）。
        if e.h as u32 > BAND_H_CAP || e.w as u32 > fb_w {
            warn[cand.min(BAND_SLOTS - 1)] = true;
            cand += 1;
            continue;
        }
        if n_win < BAND_SLOTS - 1 {
            bands[n_win] = Some(BandPlan {
                layer: e.layer,
                rect: gp::Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 },
                fallback: false,
            });
            n_win += 1;
        } else {
            warn[BAND_SLOTS - 1] = true; // 超 3 带截断：快照序前 3 优先
        }
        cand += 1;
    }
    // 底常量 fallback 带：与已选带零重叠才占第 4 槽。
    if band_bot > 0 && band_bot < fb_h {
        let fr = gp::Rect { x: 0, y: fb_h - band_bot, w: fb_w, h: band_bot };
        let overlap = bands[..n_win].iter().flatten().any(|b| rect_isect(&b.rect, &fr).is_some());
        if !overlap {
            bands[BAND_SLOTS - 1] = Some(BandPlan {
                layer: gp::WM_LAYER_SYSTEM,
                rect: fr,
                fallback: true,
            });
        }
    }
    let total = n_win + usize::from(bands[BAND_SLOTS - 1].is_some());
    (bands, warn, total as u8)
}

/// 带重放计划（纯函数）：定序 SERVICE 窗口带 → SYSTEM 窗口带与 fallback
/// （各自槽序，「序即正确性」——后画压先画，服务面视觉恒压系统面）；每带
/// ×每条 damage 求交（交域再裁回 fb 界——带矩形本 ⊆ fb，双保险零漂移），
/// 非空即出 (slot, rect) 对——slot = bands 槽位（guest 侧读该槽缓存行）。
/// full=true 时 damage 视为单全屏 rect（FULL 帧恒触发重放——保 marker
/// 确定性；重放区⊆原始 damage 界 → vgpu 上传集自然覆盖）。返回写出条数。
pub fn band_replay_plan(
    damage: &[gp::Rect],
    damage_n: usize,
    full: bool,
    fb_w: u32,
    fb_h: u32,
    bands: &[Option<BandPlan>; BAND_SLOTS],
    out: &mut [(usize, gp::Rect); BAND_SLOTS * gp::DAMAGE_MAX + 2],
) -> usize {
    // damage 帽：wire 帽 DAMAGE_MAX 双保险（out 容量公式的前提——越帽截
    // 断不越界；guest 侧恒 ≤帽）。
    let n = if full { 1 } else { damage_n.min(damage.len()).min(gp::DAMAGE_MAX) };
    let fb_rect = gp::Rect { x: 0, y: 0, w: fb_w, h: fb_h };
    let mut written = 0usize;
    for pass in 0..2 {
        for (si, b) in bands.iter().enumerate() {
            let Some(b) = b else { continue };
            let svc = b.layer == gp::WM_LAYER_SERVICE;
            if (pass == 0) != svc {
                continue; // 两遍定序：pass 0 只 SERVICE，pass 1 收 SYSTEM 与 fallback
            }
            for di in 0..n {
                let r = if full { fb_rect } else { damage[di] };
                if let Some(hit) = rect_isect(&r, &b.rect).and_then(|c| rect_isect(&c, &fb_rect)) {
                    out[written] = (si, hit);
                    written += 1;
                }
            }
        }
    }
    written
}

/// 带缓存行重放（u32 ARGB 逐像素）：A==0（`p>>24==0`——1-bit 透明键，
/// berry-gfx raster.rs argb_blit 同律）跳写保底穿透，A!=0 覆写原值（无
/// blend——半透也是不透明覆盖）；返回实际写入数（guest 侧「重放 ≥1 像素」
/// marker 判据）。长度不等按短者（调用方保证同长行切片——带行几何由
/// [`BandPlan::rect`] 单源，防御档不 panic）。
pub fn replay_rows_u32(dst: &mut [u32], src: &[u32]) -> usize {
    let mut n = 0usize;
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        if s >> 24 == 0 {
            continue; // A==0：透明键跳写（底穿透）
        }
        *d = s;
        n += 1;
    }
    n
}

/// 带缓存每槽行帽（按帧宽分档，第二轮后半 PR-3）：`min(`[`BAND_H_CAP`]`, 门 / (fb_w × 4B × [`BAND_SLOTS`]))`。
/// 带缓存布局是每槽 [`BAND_H_CAP`] 行 × 整幅宽：1088 宽 2.65 MiB 在门内，1920 宽要 4.69 MiB、越门被整个
/// 禁用——那一档的带重放（遮挡集之外的第二道防线）与 `BANDC`/`BANDR` 自证就都不存在了。分档后每槽行帽随帧宽
/// 收缩：1088 宽 225 行，1536 宽 160 行，1638 宽 150 行，1920 宽 128 行——现网的带窗（真机档竖屏
/// 状态栏窗 117 行、导航带窗 135 行；横屏 1920×1080 的状态栏窗 72 行、导航带窗 120 行〔`guest.rs`
/// `band_geometry`；行帽 128 盖得住〕；调试档带窗 44 行；fallback 底带）都在帽内；高过行帽的带窗不进
/// 缓存（只靠遮挡集那第一道防线，裁剪与叠序不变）。竖屏的导航带 135 行若出现在宽 1821 以上的屏上（现网
/// 没有）就退成那一槽不进缓存、loud 一次。
/// 行帽下限 [`BAND_ROWS_MIN`] = 117 = big 档状态栏窗高：行帽还盖得住状态栏窗才启用；不足 → 整个禁用
/// （约 2101 宽起，4K 一类，堆里放不下）。
pub const BAND_ROWS_MIN: usize = 117;

/// 带缓存每槽行数（按帧宽分档；见 [`BAND_ROWS_MIN`] 文档）。fb_w==0 → 0。
pub fn band_cache_rows(fb_w: u32) -> usize {
    if fb_w == 0 {
        return 0;
    }
    (BAND_CACHE_BYTES_MAX / (fb_w as usize * 4 * BAND_SLOTS)).min(BAND_H_CAP as usize)
}

/// 带缓存总量（boot 一次性堆分配字节数）：fb_w × 行帽 × 4B × [`BAND_SLOTS`]，行帽按帧宽分档
/// （[`band_cache_rows`]）。fb_w==0（几何未就绪）或行帽不足 [`BAND_ROWS_MIN`]（超门）→ None（guest 侧带面
/// 禁用 loud——裁剪与现网行为不变，仅无缓存/重放）。
pub fn band_cache_bytes(fb_w: u32) -> Option<usize> {
    let rows = band_cache_rows(fb_w);
    if rows < BAND_ROWS_MIN {
        return None;
    }
    Some(fb_w as usize * rows * 4 * BAND_SLOTS)
}

// —— 带区两层合成（系统栏与安全区规范 v1.0 第四节；纯面——guest 侧接线消费）——
//
// 带缓存块（boot 一次性分配的 `BAND_SLOTS × band_rows × fb_w` 个 u32）里每槽
// 前段 `band_rows × fb_w` 个 u32 仍是**桌面像素**（旧路径：SysFace/WinBand 抄
// 录、WinApp/AppCompat 重放——逐字节不动）。两层合成要的两份新状态在同一块
// 的**空闲尾段**里重划（不新分配）：
// - `under`：铺到边应用落进带行的像素（`rect.h × fb_w` 个 u32）；
// - `mask`：启动器墨面的覆盖率（`rect.h × fb_w` 个 u8，向上取整到 u32）。
// 可划区 = `[used × band_rows × fb_w, BAND_SLOTS × band_rows × fb_w)`，`used =
// 1 + 最后一个 Some 槽的下标`——不是带数：`plan_bands` 把 fallback 底带放在
// 恒第 4 槽，带数会把第 4 槽的旧缓存区算成空闲。代价是 fallback 在位的形
// （启动器没建导航带窗的过渡态）可划区为空、全部 `two_layer = false`——安全
// 退化到旧路径，不踩任何旧缓存。

/// 单带槽的两层合成重划（[`plan_band_carve`] 产物）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BandCarve {
    /// 底层行数（= 带高；`two_layer = false` 或缓存禁用时 0）。
    pub rows: usize,
    /// `under` 在带缓存块里的起点（u32 下标）。
    pub under_off: usize,
    /// `mask` 在带缓存块里的起点（**u8 下标**——把块按字节看时的偏移）。
    pub mask_off: usize,
    /// true = 本槽划得下（SYSTEM 层带 ∧ 高在行帽内 ∧ 空闲区够）；SERVICE 层
    /// 带恒 false（服务面照旧整带压在系统面之上，不做两层）。
    pub two_layer: bool,
}

/// 带缓存块重划（纯函数，零分配）：对每个 `layer == WM_LAYER_SYSTEM`（含
/// fallback 带）且 `0 < rect.h ≤ band_rows` 的槽，按槽序在空闲尾段里依次划
/// `under` + `mask`；划得下的槽 `two_layer = true`，划不下的 `two_layer = false`
/// 并把游标留给后面的槽（矮带仍可能划得下）。SERVICE 层带与高出行帽的带恒
/// false。`band_rows == 0`（带缓存禁用）或 `fb_w == 0`：有带的槽返回
/// `rows = 0 ∧ two_layer = false`（guest 侧据此整体短路）。无带的槽 `None`。
///
/// 账（1088 宽、`band_rows = 225`、状态栏 164 + 导航带 189 两槽在用——显示比例 140%）：可划
/// 450 行、需 353 行底层 + 89 行墨 = 442 行，划得下；多出第三个窗口带时可划
/// 只剩 225 行——槽 0（205 行）划得下，槽 1、槽 2 划不下。
pub fn plan_band_carve(
    bands: &[Option<BandPlan>; BAND_SLOTS],
    band_rows: usize,
    fb_w: usize,
) -> [Option<BandCarve>; BAND_SLOTS] {
    let none = BandCarve { rows: 0, under_off: 0, mask_off: 0, two_layer: false };
    let mut out = [None; BAND_SLOTS];
    if band_rows == 0 || fb_w == 0 {
        return bands.map(|b| b.map(|_| none)); // 缓存禁用 / 几何未就绪：全槽 false
    }
    let used = match bands.iter().rposition(|b| b.is_some()) {
        Some(last) => last + 1,
        None => return out,
    };
    let Some(stride) = band_rows.checked_mul(fb_w) else {
        return bands.map(|b| b.map(|_| none));
    };
    let Some(end) = stride.checked_mul(BAND_SLOTS).filter(|e| e.checked_mul(4).is_some()) else {
        return bands.map(|b| b.map(|_| none));
    };
    let mut cur = stride * used;
    for (slot, b) in bands.iter().enumerate() {
        let Some(b) = b else { continue };
        if b.layer != gp::WM_LAYER_SYSTEM || b.rect.h == 0 || b.rect.h as usize > band_rows {
            out[slot] = Some(none);
            continue;
        }
        let rows = b.rect.h as usize;
        let need_u32 = rows.checked_mul(fb_w).unwrap_or(usize::MAX);
        let mask_u32 = need_u32.saturating_add(3) / 4;
        let total = need_u32.saturating_add(mask_u32);
        if cur > end || total > end - cur {
            out[slot] = Some(none); // 划不下：游标不动，留给后面的槽
            continue;
        }
        out[slot] = Some(BandCarve {
            rows,
            under_off: cur,
            mask_off: (cur + need_u32) * 4,
            two_layer: true,
        });
        cur += total;
    }
    out
}

/// 一行两层合成（u32 像素逐个；纯函数，按**字节位置**混、不认通道——fb 像素
/// 格式由调用方打包进 `ink_px`）：`m == 0` → `dst = under`（把被旧墨改写的
/// 像素还原成应用底层）；`m == 255` → `dst = ink_px` 但字节 3（最高字节）取
/// `under` 的；其余 → 低三个字节各自 `(ink_b × m + under_b × (255 − m) + 127)
/// / 255`，字节 3 同上取 `under` 的。`ink_px` 的字节 3 须恒 0（[`pack_ink_px`]
/// 的产物即如此）。长度按短者，返回写像素数。
pub fn compose_row_u32(dst: &mut [u32], under: &[u32], mask: &[u8], ink_px: u32) -> usize {
    let n = dst.len().min(under.len()).min(mask.len());
    let ink = ink_px.to_le_bytes();
    for i in 0..n {
        let u = under[i];
        let m = mask[i];
        if m == 0 {
            dst[i] = u;
            continue;
        }
        let ub = u.to_le_bytes();
        let mut o = ink;
        if m != 255 {
            let rest = 255 - m as u32;
            for k in 0..3 {
                o[k] = ((ink[k] as u32 * m as u32 + ub[k] as u32 * rest + 127) / 255) as u8;
            }
        }
        o[3] = ub[3];
        dst[i] = u32::from_le_bytes(o);
    }
    n
}

/// 前台铺到边窗的墨色：用 [`gp::wm_foreground_app`] 取前台应用窗（可见 ∧ APP
/// 层 ∧ 非桌面旗标 ∧ 几何非空，持焦优先）；它带 [`gp::WM_WIN_F_EDGE_TO_EDGE`]
/// 时返回 `(wid, gp::wm_win_ink(&entry))`，否则 `None`（旧窗前台、桌面态、空表
/// ——两层合成不启用）。`count` 为快照有效前缀长。
pub fn fg_edge_to_edge_ink(entries: &[gp::WmEntry], count: usize) -> Option<(u16, u8)> {
    let es = &entries[..count.min(entries.len())];
    let fg = gp::wm_foreground_app(es)?;
    let e = es.iter().find(|e| e.id == fg)?;
    if gp::wm_win_edge_to_edge(e) {
        Some((e.id, gp::wm_win_ink(e)))
    } else {
        None
    }
}

/// 为一条带槽选墨色位（[`gp::WM_BAR_F_STATUS_DARK_INK`] 或
/// [`gp::WM_BAR_F_NAV_DARK_INK`]）：fallback 底带恒取导航带位；窗口带优先
/// 按快照中对应 SYSTEM 表项的 [`gp::wm_win_sys_role`] 认（`STATUS`→顶位、
/// `NAV`→底位）；未填角色（`NONE`）或其它角色时按带矩形竖向中点落屏上半/
/// 下半回退。
pub fn band_ink_bit(
    band: &BandPlan,
    entries: &[gp::WmEntry],
    count: usize,
    fb_w: u32,
    fb_h: u32,
) -> u8 {
    if band.fallback {
        return gp::WM_BAR_F_NAV_DARK_INK;
    }
    let n = count.min(entries.len());
    for e in entries.iter().take(n) {
        if e.flags & gp::WM_WIN_F_VISIBLE == 0 || e.layer != band.layer {
            continue;
        }
        if entry_rect_in_fb(e, fb_w, fb_h) == Some(band.rect) {
            match gp::wm_win_sys_role(e) {
                gp::WM_SYS_ROLE_STATUS => return gp::WM_BAR_F_STATUS_DARK_INK,
                gp::WM_SYS_ROLE_NAV => return gp::WM_BAR_F_NAV_DARK_INK,
                _ => break,
            }
        }
    }
    let mid2 = (band.rect.y as u64) * 2 + band.rect.h as u64;
    if mid2 >= fb_h as u64 {
        gp::WM_BAR_F_NAV_DARK_INK
    } else {
        gp::WM_BAR_F_STATUS_DARK_INK
    }
}

/// 带底层覆盖位图字数：`BAND_H_CAP = 225` 行 → 4 个 `u64`（256 位）。
pub const UNDER_COV_WORDS: usize = (BAND_H_CAP as usize + 63) / 64;

/// 置覆盖位图第 `row` 行（越界无操作）。
pub fn under_cov_set(bits: &mut [u64; UNDER_COV_WORDS], row: usize) {
    if row < UNDER_COV_WORDS * 64 {
        bits[row / 64] |= 1u64 << (row % 64);
    }
}

/// 清覆盖位图第 `row` 行（越界无操作）。
pub fn under_cov_clear(bits: &mut [u64; UNDER_COV_WORDS], row: usize) {
    if row < UNDER_COV_WORDS * 64 {
        bits[row / 64] &= !(1u64 << (row % 64));
    }
}

/// 覆盖位图前 `rows` 行（`0..rows`）是否全为 1（`rows == 0` 或越容 → false）。
pub fn under_cov_full(bits: &[u64; UNDER_COV_WORDS], rows: usize) -> bool {
    if rows == 0 || rows > UNDER_COV_WORDS * 64 {
        return false;
    }
    let full = rows / 64;
    let rem = rows % 64;
    for w in bits.iter().take(full) {
        if *w != u64::MAX {
            return false;
        }
    }
    if rem > 0 {
        let m = (1u64 << rem) - 1;
        if bits[full] & m != m {
            return false;
        }
    }
    true
}

/// 两半开矩形求交（u64 和防 u32 溢出——wire damage 的 w/h 为任意 u32）；
/// 空集 → None。交域宽/高 < min(两矩形宽/高) ≤ u32 域，落回 u32 安全。
fn rect_isect(a: &gp::Rect, b: &gp::Rect) -> Option<gp::Rect> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x as u64 + a.w as u64).min(b.x as u64 + b.w as u64);
    let y1 = (a.y as u64 + a.h as u64).min(b.y as u64 + b.h as u64);
    if x1 <= x0 as u64 || y1 <= y0 as u64 {
        return None;
    }
    Some(gp::Rect {
        x: x0,
        y: y0,
        w: (x1 - x0 as u64) as u32,
        h: (y1 - y0 as u64) as u32,
    })
}

// ==========================================================================
// host 测试（B1-b/c 刀面：后端状态机 / INDIRECT 链构造 / ATTACH 单段 /
// 提交序——协议编解码本体已在 berry-gpuproto B1-a 冻结，此处测后端语义；
// 波3 批B 刀面：带合成 v1 纯面——分类/带集/重放序/行重放）
// ==========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_dispatch() {
        // 状态机三态：交接字节 w → Vgpu；n/None（旧 svcmgr feeder EOF——
        // 版本混布防御）/任意野值 → Ramfb（缺省安全：交接面破绽落现役）。
        assert_eq!(backend_from_handoff(Some(HANDOFF_VGPU)), Backend::Vgpu);
        assert_eq!(backend_from_handoff(Some(HANDOFF_NONE)), Backend::Ramfb);
        assert_eq!(backend_from_handoff(None), Backend::Ramfb);
        assert_eq!(backend_from_handoff(Some(0)), Backend::Ramfb);
        assert_eq!(backend_from_handoff(Some(b'x')), Backend::Ramfb);
        assert_eq!(backend_from_handoff(Some(u8::MAX)), Backend::Ramfb);
    }

    #[test]
    fn chain_layout_and_links() {
        // 两段链（命令 → 响应）：desc 布局逐字节钉板（LE addr/len/flags/
        // next——与 berry-virtio put_desc 同构但表在 ring 页外）。
        let mut t = [0u8; 256];
        let ents = [
            ChainEnt { addr: 0x1234, len: 56, write: false },
            ChainEnt { addr: 0xabcd, len: RESP_CAP as u32, write: true },
        ];
        let n = chain_put(&mut t, &ents).unwrap();
        assert_eq!(n, 32);
        assert_eq!(vio::get_u64(&t, 0).unwrap(), 0x1234);
        assert_eq!(vio::get_u32(&t, 8).unwrap(), 56);
        assert_eq!(vio::get_u16(&t, 12).unwrap(), vio::DESC_F_NEXT);
        assert_eq!(vio::get_u16(&t, 14).unwrap(), 1); // next = 表内下家 1
        assert_eq!(vio::get_u64(&t, 16).unwrap(), 0xabcd);
        assert_eq!(vio::get_u32(&t, 24).unwrap(), RESP_CAP as u32);
        assert_eq!(vio::get_u16(&t, 28).unwrap(), vio::DESC_F_WRITE); // 末项收链无 NEXT
        assert_eq!(vio::get_u16(&t, 30).unwrap(), 0);
        // 单段链（间接头恰指表首）：唯一项 = 末项,flags 恰 WRITE 无 NEXT。
        let n1 = chain_put(&mut t, &ents[..1]).unwrap();
        assert_eq!(n1, 16);
        assert_eq!(vio::get_u16(&t, 12).unwrap(), 0);
    }

    #[test]
    fn chain_rejects() {
        let mut t = [0u8; 256];
        // 空链 / 超 CHAIN_MAX / 表切片不足 / 零长 / 零址 → None。
        assert!(chain_put(&mut t, &[]).is_none());
        let full: Vec<ChainEnt> =
            (0..CHAIN_MAX + 1).map(|i| ChainEnt { addr: i as u64 + 1, len: 4, write: false }).collect();
        assert!(chain_put(&mut t, &full).is_none());
        let ok: Vec<ChainEnt> =
            (0..CHAIN_MAX).map(|i| ChainEnt { addr: i as u64 + 1, len: 4, write: false }).collect();
        assert!(chain_put(&mut t, &ok).is_some()); // 恰满过（sanity）
        let mut tiny = [0u8; 15];
        assert!(chain_put(&mut tiny, &ok[..1]).is_none()); // 放不下一条
        assert!(chain_put(&mut t, &[ChainEnt { addr: 1, len: 0, write: false }]).is_none());
        assert!(chain_put(&mut t, &[ChainEnt { addr: 0, len: 4, write: false }]).is_none());
    }

    #[test]
    fn attach_single_contiguous_entry() {
        // fb 窗连续物理段单 entry：1080P/800×600 两档 + 拒面三连。
        let (a, l) = attach_entry(0x7b2e_0000, 8_294_400).unwrap();
        assert_eq!((a, l), (0x7b2e_0000, 8_294_400));
        let (a, l) = attach_entry(0x1000, 1_920_000).unwrap();
        assert_eq!((a, l), (0x1000, 1_920_000));
        assert!(attach_entry(0, 4096).is_none());
        assert!(attach_entry(0x1000, 0).is_none());
        assert!(attach_entry(0x1000, u32::MAX as u64 + 1).is_none());
    }

    #[test]
    fn wait_spin_window_covers_full_upload_and_stays_short() {
        // 自旋窗罩得住整幅上传的实测上限（迹点里整幅上传到下一条命令 0.76 到 1.83 毫秒，
        // 21 靴）并留至少一毫秒余量，又远短于一个时间片：自旋再久也比「睡下去排到
        // 别人时间片后面」快。步长与旧形相同。判步本身在 berry-virtio 有测试。
        assert!(WAIT_SPIN_NS >= 1_831_000 + 1_000_000);
        assert!(WAIT_SPIN_NS <= 5_000_000);
        assert_eq!(WAIT_SLEEP_STEP_NS, 1_000_000);
    }

    #[test]
    fn live_handoff_decision_and_resource_id() {
        // 恰四位全置才续用：装载器离开时的样子。
        assert!(device_left_live(vio::ST_LIVE));
        assert_eq!(vio::ST_LIVE, 0xF);
        // 少一位：没走到 DRIVER_OK 的驱动留下的；多一位：设备自断后的 NEEDS_RESET。
        for s in [0x7, 0x0, 0x1F, 0x3F, 0xEF] {
            assert!(!device_left_live(s), "状态 {s:#x} 不续用");
        }
        // 资源号：续用另建 2 号（装载器的 1 号还在扫描），复位初始化用 1 号。
        assert_eq!(resource_id(true), RES_ADOPT);
        assert_eq!(resource_id(false), RES_RESET);
        assert_ne!(RES_RESET, RES_ADOPT);
        assert!(vgp::is_cmd(vgp::CMD_RESOURCE_UNREF), "切换后撤掉装载器那份资源用的命令在册");
    }

    #[test]
    fn init_sequence_order() {
        // 提交序钉板①：初始化链四命令——DISPLAY_INFO 先验往返、SET_SCANOUT
        // 殿后（require_backing 序执法,反序 = 设备侧 RESP_ERR 族）。
        assert_eq!(INIT_SEQ[0], vgp::CMD_GET_DISPLAY_INFO);
        assert_eq!(INIT_SEQ[1], vgp::CMD_RESOURCE_CREATE_2D);
        assert_eq!(INIT_SEQ[2], vgp::CMD_RESOURCE_ATTACH_BACKING);
        assert_eq!(INIT_SEQ[3], vgp::CMD_SET_SCANOUT);
        // 全员在册 2D 九命令集（wire 合法性——gpuproto 单源判定）。
        for &k in &INIT_SEQ {
            assert!(vgp::is_cmd(k));
        }
    }

    #[test]
    fn frame_flush_sequence_and_shapes() {
        // 提交序钉板②：全帧提交对——TRANSFER 先 FLUSH 后,两帧可各自
        // 恰长解析回同参（round-trip),矩形/offset/resource_id 三域对拍。
        let mut out = [0u8; 128];
        let (n_t, n_f) = frame_flush_cmds(&mut out, 1920, 1080, 7).unwrap();
        assert_eq!(n_t, vgp::CMD_TRANSFER_TO_HOST_2D_SZ);
        assert_eq!(n_f, vgp::CMD_RESOURCE_FLUSH_SZ);
        let (_, t) = vgp::parse_transfer_to_host_2d(&out[..n_t]).unwrap();
        assert_eq!(t.r, vgp::Rect::new(0, 0, 1920, 1080));
        assert_eq!(t.offset, 0);
        assert_eq!(t.resource_id, 7);
        let (_, f) = vgp::parse_resource_flush(&out[n_t..n_t + n_f]).unwrap();
        assert_eq!(f.r, vgp::Rect::new(0, 0, 1920, 1080));
        assert_eq!(f.resource_id, 7);
        // 尾随字节拒面（帧边界执法——顺带钉住 n_t+n_f 不越 128B out）。
        let mut trailing = out[..n_t + n_f].to_vec();
        trailing.push(0);
        assert!(vgp::parse_transfer_to_host_2d(&trailing[..n_t + 1]).is_none());
        // out 切片不足 → None 不截断。
        let mut small = [0u8; 40];
        assert!(frame_flush_cmds(&mut small, 800, 600, 1).is_none());
    }

    #[test]
    fn dma_layout_disjoint() {
        // DMA 布局三缓冲互不重叠（page1 内 64/512 边界 + 容量帽恰容）：
        // cmd ≤ 56B < RESP_OFF；resp ≤ 408B；ind ≤ 256B;page 幅 4096 内。
        assert!(vgp::CMD_TRANSFER_TO_HOST_2D_SZ as u64 <= RESP_OFF);
        assert!(RESP_CAP as u64 + RESP_OFF <= IND_OFF);
        assert!((IND_OFF as usize + CHAIN_MAX * vio::DESC_SZ) <= 4096);
        assert_eq!(RESP_CAP, 408);
        assert_eq!(CHAIN_MAX, 16);
        assert_eq!(vio::DESC_SZ, 16);
    }

    // —— v2 帧批面测试（per-rect + 异步发车——矩形编码链/回执桶/布局）——

    #[test]
    fn v2_async_dma_layout_disjoint() {
        // v2 批区与 v1 同步三缓冲区互不重叠 + 页内封闭 + 槽几何钉板：
        // 同步区 [0,768) = CMD 0..64 / RESP 64..472 / IND 512..768；
        // 批区 [768,1848) = cmds 768..1344 / resp 桶 1344..1560 / ind 表 1560..1848。
        assert_eq!(ACMD_OFF, IND_OFF + (CHAIN_MAX * vio::DESC_SZ) as u64);
        assert_eq!(ACMD_OFF + (FRAME_CMD_MAX * ACMD_SZ) as u64, ARESP_OFF);
        assert_eq!(
            ARESP_OFF + (FRAME_CMD_MAX * vgp::RESP_OK_NODATA_SZ) as u64,
            AIND_OFF
        );
        assert_eq!(
            AIND_OFF + (FRAME_CMD_MAX * 2 * vio::DESC_SZ) as u64,
            1848
        );
        assert!(1848 <= 4096);
        // 槽容量：cmd 槽 ≥ 最大命令帧 56B；resp 槽 = 恰长 24B；批命令帽 ≤
        // virtqueue qsize 16（单帧在途结构背压——guest 面再钉）。
        assert!(ACMD_SZ >= vgp::CMD_TRANSFER_TO_HOST_2D_SZ);
        assert!(ACMD_SZ >= vgp::CMD_RESOURCE_FLUSH_SZ);
        assert_eq!(FLUSH_RECT_MAX, 8);
        assert_eq!(FRAME_CMD_MAX, 9);
        assert!(FRAME_CMD_MAX <= 16);
    }

    #[test]
    fn v2_rects_clip_into_shapes() {
        // 裁剪语义与 guest blit 路同构：交域非空才留、包络 = 并集外接。
        let mut dst = [vgp::Rect::new(0, 0, 0, 0); FLUSH_RECT_MAX];
        // ① 全界内三矩形（gfxdemo 半帧对 + 角块）→ 全留,包络 = 外接。
        let src = [
            vgp::Rect::new(0, 0, 800, 300),
            vgp::Rect::new(0, 300, 800, 300),
            vgp::Rect::new(16, 32, 8, 16),
        ];
        let (k, env) = rects_clip_into(&mut dst, &src, 800, 600).unwrap();
        assert_eq!(k, 3);
        assert_eq!(env, vgp::Rect::new(0, 0, 800, 600));
        assert_eq!(dst[0], src[0]);
        assert_eq!(dst[1], src[1]);
        assert_eq!(dst[2], src[2]);
        // ② 部分越界 → 夹到界内（u64 和防溢出口径：x+w 超 u32 也不炸）。
        let src = [vgp::Rect::new(700, 500, u32::MAX, u32::MAX)];
        let (k, env) = rects_clip_into(&mut dst, &src, 800, 600).unwrap();
        assert_eq!(k, 1);
        assert_eq!(dst[0], vgp::Rect::new(700, 500, 100, 100));
        assert_eq!(env, vgp::Rect::new(700, 500, 100, 100));
        // ③ 全界外/零面积 → kept=0 + 全零哨兵（「无 damage 不提交」判据）。
        let (k, env) =
            rects_clip_into(&mut dst, &[vgp::Rect::new(900, 0, 10, 10)], 800, 600).unwrap();
        assert_eq!((k, env), (0, vgp::Rect::new(0, 0, 0, 0)));
        let (k, _) =
            rects_clip_into(&mut dst, &[vgp::Rect::new(10, 10, 0, 5)], 800, 600).unwrap();
        assert_eq!(k, 0);
        // ④ 混合：一留一弃,包络只圈留者。
        let src = [
            vgp::Rect::new(100, 100, 50, 50),
            vgp::Rect::new(0, 700, 50, 50),
        ];
        let (k, env) = rects_clip_into(&mut dst, &src, 800, 600).unwrap();
        assert_eq!(k, 1);
        assert_eq!(env, vgp::Rect::new(100, 100, 50, 50));
        // ⑤ src 超 dst 容 → None（调用方 bug 拒面）。
        let big: Vec<vgp::Rect> =
            (0..FLUSH_RECT_MAX + 1).map(|i| vgp::Rect::new(i as u32, 0, 4, 4)).collect();
        assert!(rects_clip_into(&mut dst, &big, 800, 600).is_none());
    }

    #[test]
    fn v2_frame_flush_batch_per_rect_shapes() {
        // K=3 逐矩形批：4 命令（3×TRANSFER 槽 0..2 + FLUSH 槽 3）——逐槽
        // round-trip 对拍（rect/offset/resource_id）、offset = y×stride+x×4
        // （QEMU transfer 行循环口径）、FLUSH = 包络 + fence 回显位。
        let mut b = [0u8; FRAME_CMD_MAX * ACMD_SZ];
        let rects = [
            vgp::Rect::new(0, 0, 800, 300),
            vgp::Rect::new(0, 300, 400, 100),
            vgp::Rect::new(700, 500, 100, 100),
        ];
        let env = vgp::Rect::new(0, 0, 800, 600);
        let n = frame_flush_batch(&mut b, 1, 800, 600, &rects, &env, 0xAB).unwrap();
        assert_eq!(n, 4);
        let stride = 800u64 * 4;
        for (i, &r) in rects.iter().enumerate() {
            let slot = &b[i * ACMD_SZ..][..vgp::CMD_TRANSFER_TO_HOST_2D_SZ];
            let (h, t) = vgp::parse_transfer_to_host_2d(slot).unwrap();
            assert_eq!(h.kind, vgp::CMD_TRANSFER_TO_HOST_2D);
            assert_eq!(h.flags, 0); // TRANSFER 恒不带 fence（fence 只锚 FLUSH）
            assert_eq!(t.r, r);
            assert_eq!(t.offset, stride * r.y as u64 + 4 * r.x as u64);
            assert_eq!(t.resource_id, 1);
        }
        let fslot = &b[3 * ACMD_SZ..][..vgp::CMD_RESOURCE_FLUSH_SZ];
        let (h, f) = vgp::parse_resource_flush(fslot).unwrap();
        assert_eq!(h.kind, vgp::CMD_RESOURCE_FLUSH);
        assert_eq!(h.flags, vgp::FLAG_FENCE);
        assert_eq!(h.fence_id, 0xAB);
        assert_eq!(f.r, env);
        assert_eq!(f.resource_id, 1);
        // 槽内尾随（槽 64B > 命令 56B）不碍——解析恰长门按切片执法。
    }

    #[test]
    fn v2_frame_flush_batch_full_matches_v1() {
        // 全帧回退形态零漂移锚：批 K=1 全帧矩形 vs v1 `frame_flush_cmds`
        // 全帧对——TRANSFER 槽逐字节相同;FLUSH 槽除 flags/fence_id（v2 置
        // fence 回显位）外逐字节相同。
        let mut v1 = [0u8; 128];
        let (n_t, n_f) = frame_flush_cmds(&mut v1, 800, 600, 3).unwrap();
        let mut b = [0u8; FRAME_CMD_MAX * ACMD_SZ];
        let full = vgp::Rect::new(0, 0, 800, 600);
        let n = frame_flush_batch(&mut b, 3, 800, 600, &[full], &full, 7).unwrap();
        assert_eq!(n, 2);
        assert_eq!(&b[..n_t], &v1[..n_t]); // TRANSFER 全帧：offset=0 同形
        let fs = &b[ACMD_SZ..][..n_f];
        let (h, f) = vgp::parse_resource_flush(fs).unwrap();
        let (_, f1) = vgp::parse_resource_flush(&v1[n_t..n_t + n_f]).unwrap();
        assert_eq!((h.flags, h.fence_id), (vgp::FLAG_FENCE, 7));
        assert_eq!(f, f1); // FLUSH 体（rect/resource_id）与 v1 全等
        assert_eq!(fs[..4], v1[n_t..n_t + 4]); // 头 kind 域相同（flags = fence 位差,上文已断）
        assert_eq!(fs[16..], v1[n_t + 16..n_t + n_f]); // ctx/ring/pad 起同
    }

    #[test]
    fn v2_frame_flush_batch_rejects() {
        // 拒面六连：空集 / 超帽 / 越界矩形 / 越界包络 / 零面积 / out 不足。
        let mut b = [0u8; FRAME_CMD_MAX * ACMD_SZ];
        let env = vgp::Rect::new(0, 0, 800, 600);
        assert!(frame_flush_batch(&mut b, 1, 800, 600, &[], &env, 1).is_none());
        let nine: Vec<vgp::Rect> =
            (0..FLUSH_RECT_MAX + 1).map(|i| vgp::Rect::new(i as u32 * 8, 0, 8, 8)).collect();
        assert!(frame_flush_batch(&mut b, 1, 800, 600, &nine, &env, 1).is_none());
        let over = [vgp::Rect::new(790, 0, 20, 10)];
        assert!(frame_flush_batch(&mut b, 1, 800, 600, &over, &env, 1).is_none());
        let okr = [vgp::Rect::new(0, 0, 10, 10)];
        let bad_env = vgp::Rect::new(0, 0, 900, 600);
        assert!(frame_flush_batch(&mut b, 1, 800, 600, &okr, &bad_env, 1).is_none());
        let zero = [vgp::Rect::new(0, 0, 0, 10)];
        assert!(frame_flush_batch(&mut b, 1, 800, 600, &zero, &env, 1).is_none());
        let mut tiny = [0u8; 64];
        assert!(frame_flush_batch(&mut tiny, 1, 800, 600, &okr, &env, 1).is_none());
        // 恰满帽 K=8 过（sanity）。
        let eight: Vec<vgp::Rect> =
            (0..FLUSH_RECT_MAX).map(|i| vgp::Rect::new(i as u32 * 8, 0, 8, 8)).collect();
        assert_eq!(frame_flush_batch(&mut b, 1, 800, 600, &eight, &env, 1).unwrap(), 9);
    }

    #[test]
    fn v2_batch_resps_ok_bucket() {
        // 回执桶：全 OK + 末命令 fence 回显 → true;错误族/缺回显/错值/
        // 截断/空批 → false（错误族与 NODATA 同形 24B——parse 恰长+kind 门）。
        let mk = |flags: u32, fence: u64| {
            let mut out = [0u8; 24];
            let hdr = vgp::CtrlHdr {
                kind: vgp::RESP_OK_NODATA,
                flags,
                fence_id: fence,
                ctx_id: 0,
                ring_idx: 0,
            };
            vgp::encode_resp_nodata(&mut out, &hdr).unwrap();
            out
        };
        let mut bucket = [0u8; FRAME_CMD_MAX * vgp::RESP_OK_NODATA_SZ];
        for i in 0..3 {
            let s = mk(0, 0);
            bucket[i * 24..(i + 1) * 24].copy_from_slice(&s);
        }
        let last = mk(vgp::FLAG_FENCE, 42);
        bucket[3 * 24..4 * 24].copy_from_slice(&last);
        assert!(batch_resps_ok(&bucket, 4, 42));
        // 末命令缺 fence 回显。
        let nof = mk(0, 42);
        bucket[3 * 24..4 * 24].copy_from_slice(&nof);
        assert!(!batch_resps_ok(&bucket, 4, 42));
        // 回显 fence 值错。
        let wrong = mk(vgp::FLAG_FENCE, 41);
        bucket[3 * 24..4 * 24].copy_from_slice(&wrong);
        assert!(!batch_resps_ok(&bucket, 4, 42));
        // 中位命令错误族（kind 门拒）。
        let mut err = [0u8; 24];
        vgp::encode_resp_err(
            &mut err,
            &vgp::CtrlHdr {
                kind: vgp::RESP_ERR_INVALID_PARAMETER,
                flags: 0,
                fence_id: 0,
                ctx_id: 0,
                ring_idx: 0,
            },
        )
        .unwrap();
        bucket[24..48].copy_from_slice(&err);
        bucket[3 * 24..4 * 24].copy_from_slice(&last);
        assert!(!batch_resps_ok(&bucket, 4, 42));
        // 桶截断 / n=0 / n 超帽。
        assert!(!batch_resps_ok(&bucket[..3 * 24], 4, 42));
        assert!(!batch_resps_ok(&bucket, 0, 42));
        assert!(!batch_resps_ok(&bucket, FRAME_CMD_MAX + 1, 42));
    }

    // —— 波3 批B 带合成 v1 测试（分类/带集/重放序/行重放——纯逻辑零 QEMU）——

    /// 快照表项构造助手（x/y/w/h 即有效几何域——WmEntry 语义）。
    fn wm_ent(id: u16, layer: u8, flags: u8, x: u16, y: u16, w: u16, h: u16) -> gp::WmEntry {
        gp::WmEntry { id, parent: 0, group: 0, x, y, w, h, layer, z: 0, flags }
    }

    #[test]
    fn classify_surface_seven_classes() {
        // 语义表七类（SPEC-batchB §5 矩阵 1 + C6 的 Unknown）：0xFFFF 值域档
        // 优先于 wid 查表（id 恰 0xFFFF 的窗不冒领）；wid 不在快照 → Unknown
        // （C6 不上屏——暂缓与回退归 guest 侧）；InternalRefresh 为内部调用点
        // 专值，classify 永不产出——枚举七变体互异自证。
        let entries = [
            wm_ent(7, gp::WM_LAYER_SYSTEM, gp::WM_WIN_F_VISIBLE, 0, 0, 800, 100),
            wm_ent(9, gp::WM_LAYER_SERVICE, gp::WM_WIN_F_VISIBLE, 0, 0, 800, 44),
            wm_ent(11, gp::WM_LAYER_APP, gp::WM_WIN_F_VISIBLE, 0, 0, 800, 400),
            wm_ent(13, gp::WM_LAYER_APP, 0, 0, 0, 800, 400), // APP 隐藏窗
            wm_ent(0xFFFF, gp::WM_LAYER_SYSTEM, gp::WM_WIN_F_VISIBLE, 0, 0, 800, 40),
        ];
        assert_eq!(classify_surface(SYS_SURFACE_ID, &entries, 5), SurfaceClass::SysFace);
        assert_eq!(classify_surface(0, &entries, 5), SurfaceClass::AppCompat);
        assert_eq!(classify_surface(999, &entries, 5), SurfaceClass::Unknown); // 未知 wid
        assert_eq!(classify_surface(0x1_0000, &entries, 5), SurfaceClass::Unknown); // u16 域外
        assert_eq!(classify_surface(7, &entries, 5), SurfaceClass::WinBand); // SYSTEM 层
        assert_eq!(classify_surface(9, &entries, 5), SurfaceClass::WinBand); // SERVICE 层
        assert_eq!(classify_surface(11, &entries, 5), SurfaceClass::WinApp);
        assert_eq!(classify_surface(13, &entries, 5), SurfaceClass::Hidden); // vis=false
        // 快照有效前缀（count=0 = 空快照 → 一切 wid 走 Unknown）。
        assert_eq!(classify_surface(9, &entries, 0), SurfaceClass::Unknown);
        let seven = [
            SurfaceClass::SysFace,
            SurfaceClass::InternalRefresh,
            SurfaceClass::AppCompat,
            SurfaceClass::WinBand,
            SurfaceClass::WinApp,
            SurfaceClass::Hidden,
            SurfaceClass::Unknown,
        ];
        for i in 0..seven.len() {
            for j in (i + 1)..seven.len() {
                assert_ne!(seven[i], seven[j]);
            }
        }
    }

    // —— C2/C6 裁剪与遮挡纯面测试（桌面自窗判别 / 前台真值 / 遮挡集 / 矩形差集 / 带内点）——

    /// 800×600 横屏现网形：gfx 先建的全屏 APP 窗（冒烟形）+ 启动器自窗对
    /// （状态栏 117px + 桌面）+ 一个带焦点的应用窗。
    fn table_prod() -> [gp::WmEntry; 4] {
        let mut t = [wm_entry_zero(); 4];
        t[0] = wm_ent(1, gp::WM_LAYER_APP, gp::WM_WIN_F_VISIBLE, 0, 117, 800, 483); // gfxdemo 遗留
        t[1] = wm_ent(2, gp::WM_LAYER_SYSTEM, gp::WM_WIN_F_VISIBLE, 0, 0, 800, 117); // 状态栏
        t[2] = wm_ent(3, gp::WM_LAYER_APP, gp::WM_WIN_F_VISIBLE, 0, 117, 800, 483); // 桌面自窗
        t[3] = wm_ent(4, gp::WM_LAYER_APP, gp::WM_WIN_F_VISIBLE | gp::WM_WIN_F_FOCUSED, 0, 117, 800, 483); // 应用窗
        t
    }

    fn wm_entry_zero() -> gp::WmEntry {
        gp::WmEntry { id: 0, parent: 0, group: 0, x: 0, y: 0, w: 0, h: 0, layer: 0, z: 0, flags: 0 }
    }

    const VIS: u8 = gp::WM_WIN_F_VISIBLE;
    const FOC: u8 = gp::WM_WIN_F_FOCUSED;
    const DESK: u8 = gp::WM_WIN_F_DESKTOP;

    /// 带桌面旗标的现网形（集成头串口 `guifbd: tbl e` 的实形）：gfx 先建的全屏
    /// APP 窗（不带旗标）+ 启动器自窗对（状态栏 SYSTEM 带旗标、桌面 APP 带旗标）
    /// + 一个带焦点的应用窗（不带旗标）。应用窗建出后焦点在它身上。
    fn table_flagged() -> [gp::WmEntry; 4] {
        let mut t = [wm_entry_zero(); 4];
        t[0] = wm_ent(1, gp::WM_LAYER_APP, VIS, 0, 0, 800, 600); // gfxdemo 遗留（开机自验）
        t[1] = wm_ent(2, gp::WM_LAYER_SYSTEM, VIS | DESK, 0, 0, 800, 117); // 状态栏自窗
        t[2] = wm_ent(3, gp::WM_LAYER_APP, VIS | DESK, 0, 117, 800, 483); // 桌面自窗
        t[3] = wm_ent(4, gp::WM_LAYER_APP, VIS | FOC, 0, 117, 800, 483); // 应用窗（聚焦）
        t
    }

    #[test]
    fn desktop_self_by_flag_wins_over_layout() {
        // 旗标路：状态栏 = 第一条带旗标的 SYSTEM 项，桌面 = 第一条带旗标的 APP 项。
        let t = table_flagged();
        assert!(desktop_flag_present(&t, 4));
        assert_eq!(desktop_self(&t, 4, 800), (Some(1), Some(2)));
        // 同一张表拿掉旗标 → 启发式路（回退）给出同一答案（两条紧邻的现网形两条路一致）。
        let mut t0 = table_flagged();
        for e in t0.iter_mut() {
            e.flags &= !DESK;
        }
        assert!(!desktop_flag_present(&t0, 4));
        assert_eq!(desktop_self(&t0, 4, 800), (Some(1), Some(2)));
        assert_eq!(desktop_self(&t0, 4, 800), desktop_self_heuristic(&t0, 4, 800));
        // 启发式的失效面 ①——别的进程的建窗插在两条之间：启发式把插入的窗错认成
        // 桌面，旗标路照认真桌面。
        let mut t1 = [wm_entry_zero(); 5];
        let tf = table_flagged();
        t1[0] = tf[0];
        t1[1] = tf[1]; // 状态栏（带旗标）
        t1[2] = wm_ent(7, gp::WM_LAYER_APP, VIS, 0, 117, 800, 200); // 插进来的别家 APP 窗
        t1[3] = tf[2]; // 桌面（带旗标）
        t1[4] = tf[3];
        assert_eq!(desktop_self_heuristic(&t1, 5, 800), (Some(1), Some(2))); // 启发式错认 7 为桌面
        assert_eq!(desktop_self(&t1, 5, 800), (Some(1), Some(3)));
        // 启发式的失效面 ②——状态栏不是整宽顶条（横屏改成 44 高、或缩进）：启发式整对
        // None，旗标路不受几何影响。
        let mut t2 = table_flagged();
        t2[1].y = 4;
        t2[1].h = 110;
        assert_eq!(desktop_self_heuristic(&t2, 4, 800), (None, None));
        assert_eq!(desktop_self(&t2, 4, 800), (Some(1), Some(2)));
        // 导航带窗（SYSTEM 层、带旗标——简报 S4 启动器建的第三枚窗）：不占状态栏与
        // 桌面两槽（状态栏仍是第一条带旗标 SYSTEM 项）。
        let mut t3 = [wm_entry_zero(); 5];
        t3[..4].copy_from_slice(&table_flagged());
        t3[4] = wm_ent(5, gp::WM_LAYER_SYSTEM, VIS | DESK, 0, 556, 800, 44);
        assert_eq!(desktop_self(&t3, 5, 800), (Some(1), Some(2)));
        // 导航带窗先于桌面窗建出（建窗序 状态栏 → 导航带 → 桌面）：旗标路仍按层认。
        let mut t4 = [wm_entry_zero(); 5];
        t4[0] = tf[0];
        t4[1] = tf[1];
        t4[2] = wm_ent(5, gp::WM_LAYER_SYSTEM, VIS | DESK, 0, 556, 800, 44);
        t4[3] = tf[2];
        t4[4] = tf[3];
        assert_eq!(desktop_self(&t4, 5, 800), (Some(1), Some(3)));
        // 只有状态栏一条（启动器建两条窗之间的过渡拍）：桌面 None，不是失效。
        assert_eq!(desktop_self(&t, 2, 800), (Some(1), None));
        // 失效面 ④——非桌面壳的窗长成「整宽顶条 SYSTEM + 紧随 APP」：没有旗标时
        // 启发式误认；同一张表只要有旗标在就不走启发式。
        let mut t5 = [wm_entry_zero(); 3];
        t5[0] = wm_ent(9, gp::WM_LAYER_SYSTEM, VIS, 0, 0, 800, 40);
        t5[1] = wm_ent(8, gp::WM_LAYER_APP, VIS, 0, 40, 800, 560);
        assert_eq!(desktop_self(&t5, 2, 800), (Some(0), Some(1))); // 老 wmd：误认
        t5[2] = wm_ent(3, gp::WM_LAYER_APP, VIS | DESK, 0, 117, 800, 483); // 桌面壳的桌面窗
        assert_eq!(desktop_self(&t5, 3, 800), (None, Some(2))); // 旗标路：不认 9/8
        // 旗标只认前缀内的项；带旗标的项按层各归其槽（旗标在 APP 层项上就是桌面）。
        let mut t6 = table_flagged();
        t6[0].flags |= DESK;
        assert_eq!(desktop_self(&t6, 1, 800), (None, Some(0)));
        assert_eq!(desktop_self(&t6, 2, 800), (Some(1), Some(0)));
        // 空表。
        let empty: [gp::WmEntry; 0] = [];
        assert!(!desktop_flag_present(&empty, 0));
        assert_eq!(desktop_self(&empty, 0, 800), (None, None));
    }

    #[test]
    fn fg_app_count_flag_path_matches_wm_foreground_app() {
        // 口径对齐：可见 ∧ APP 层 ∧ 不带旗标 ∧ 几何非空。表里有旗标时恒 Some。
        let t = table_flagged();
        assert_eq!(fg_app_count(&t, 4, None), Some(2)); // gfx 遗留 + 应用窗（desk 形参不参与）
        assert_eq!(fg_app_count(&t, 4, Some(0)), Some(2));
        // 开机那一拍：表里只有 gfx 遗留窗、桌面壳还没建窗——表里没有旗标，仍是回退路
        // （真值未知 `?`，集成头串口 `fg=?` 的那一行；桌面壳建窗后即走旗标路）。
        assert_eq!(fg_app_count(&t, 1, None), None);
        assert_eq!(desktop_self(&t, 1, 800), (None, None));
        // 桌面壳建好、应用窗还没建：前台为假，真值已知（集成头串口 `fg=? desk=0` 那一行
        // 的时序在旗标路下是：桌面窗带旗标一到就是 `fg=0`）。
        let mut t2 = [wm_entry_zero(); 3];
        let tf = table_flagged();
        t2[0] = tf[0];
        t2[1] = tf[1];
        t2[2] = tf[2];
        assert_eq!(fg_app_count(&t2, 3, None), Some(1)); // gfx 遗留窗算前台应用（它确实在屏上）
        assert_eq!(fg_app_count(&t2, 3, Some(2)), Some(1));
        t2[0].flags = 0; // gfx 遗留窗销掉（gfxdemo 退场）
        assert_eq!(fg_app_count(&t2, 3, None), Some(0));
        // 应用窗隐藏 / 零面积 → 不算。
        let mut t3 = table_flagged();
        t3[0].flags = 0;
        t3[3].flags = 0;
        assert_eq!(fg_app_count(&t3, 4, None), Some(0));
        t3[3].flags = VIS | FOC;
        t3[3].w = 0;
        assert_eq!(fg_app_count(&t3, 4, None), Some(0));
        t3[3].w = 483;
        // 桌面自窗可见但带旗标 → 恒不算前台（即便它聚焦）。
        let mut t4 = table_flagged();
        t4[0].flags = 0;
        t4[2].flags |= FOC;
        t4[3].flags = VIS;
        assert_eq!(fg_app_count(&t4, 4, None), Some(1));
        t4[3].flags = 0;
        assert_eq!(fg_app_count(&t4, 4, None), Some(0));
        // 与 gp::wm_foreground_app 逐表对拍（两边「有没有前台应用」同答。GUI 根修第二轮
        // 后半 SV-7 起 wm_foreground_app 也查有效几何非空——零面积的表钉在下面）。
        let mut tables: Vec<Vec<gp::WmEntry>> = vec![
            table_flagged().to_vec(),
            t2.to_vec(),
            t3.to_vec(),
            t4.to_vec(),
            table_prod().to_vec(),
        ];
        // SV-7 零面积表：唯一的应用窗被系统窗全覆盖（w=0），持焦——两边都不算前台。
        let mut zero = table_flagged();
        zero[0].flags = 0;
        zero[3].w = 0;
        tables.push(zero.to_vec());
        let mut zero_h = table_flagged();
        zero_h[0].flags = 0;
        zero_h[3].h = 0;
        tables.push(zero_h.to_vec());
        assert_eq!(fg_app_count(&zero, 4, None), Some(0));
        assert_eq!(gp::wm_foreground_app(&zero), None, "零面积应用窗：协议单源也不算前台");
        let mut hidden_all = table_flagged();
        for e in hidden_all.iter_mut() {
            e.flags &= !VIS;
        }
        tables.push(hidden_all.to_vec());
        let mut svc = table_flagged();
        svc[3].layer = gp::WM_LAYER_SERVICE;
        tables.push(svc.to_vec());
        let mut desk_hidden = table_flagged();
        desk_hidden[2].flags &= !VIS;
        tables.push(desk_hidden.to_vec());
        for (k, tab) in tables.iter().enumerate() {
            let mine = fg_app_count(tab, tab.len(), desktop_self(tab, tab.len(), 800).1);
            let theirs = gp::wm_foreground_app(tab).is_some();
            assert_eq!(
                mine.map(|n| n > 0),
                Some(theirs),
                "table {}: guifbd {:?} vs wm_foreground_app {}",
                k,
                mine,
                theirs
            );
        }
        // 回退路（无旗标）的旧行为不变：认不出桌面而又有可见 APP 窗 → None。
        let tp = table_prod();
        assert_eq!(fg_app_count(&tp, 4, None), None);
        assert_eq!(fg_app_count(&tp, 4, Some(2)), Some(2));
    }

    #[test]
    fn occluders_flag_path_excludes_all_desktop_shell_windows() {
        // 旗标路：不在 SERVICE 层的带旗标窗一律不挡启动器整帧——别家建窗插进自窗对之间、导航带窗
        // 在表，遮挡集都只含应用窗与服务窗。
        let mut out = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::WM_WINDOWS_MAX + 1];
        let nav = Some(gp::Rect { x: 0, y: 556, w: 800, h: 44 });
        let tf = table_flagged();
        let mut t = [wm_entry_zero(); 6];
        t[0] = tf[0];
        t[1] = tf[1]; // 状态栏（带旗标，整宽顶条）
        t[2] = wm_ent(7, gp::WM_LAYER_APP, VIS, 0, 117, 800, 200); // 插进来的别家 APP 窗
        t[3] = tf[2]; // 桌面（带旗标）
        t[4] = tf[3]; // 应用窗（聚焦）
        t[5] = wm_ent(5, gp::WM_LAYER_SYSTEM, VIS | DESK, 0, 556, 800, 44); // 导航带窗
        // SysFace：gfx 遗留 + 别家 7 + 应用窗三条；状态栏/桌面/导航带（带旗标）不挡。
        let n = occluders_above(&t, 6, OcclSubject::SysFace, 800, 600, None, &mut out);
        assert_eq!(n, 3);
        assert_eq!(out[0], gp::Rect { x: 0, y: 0, w: 800, h: 600 });
        assert_eq!(out[1], gp::Rect { x: 0, y: 117, w: 800, h: 200 });
        assert_eq!(out[2], gp::Rect { x: 0, y: 117, w: 800, h: 483 });
        // 同一张表拿掉旗标（回退路）：启发式把 7 错认成桌面 → 7 不挡、真桌面被当成
        // 应用窗挡启动器整帧——这就是「桌面画不出来」的那一形。
        let mut t0 = t;
        for e in t0.iter_mut() {
            e.flags &= !DESK;
        }
        let n = occluders_above(&t0, 6, OcclSubject::SysFace, 800, 600, None, &mut out);
        assert_eq!(n, 3);
        assert_eq!(out[1], gp::Rect { x: 0, y: 117, w: 800, h: 483 }); // 真桌面进了遮挡集
        assert!(out[..n].iter().all(|r| r.h != 200)); // 别家 7 反而不挡
        // 应用窗（下标 4，聚焦）为主体：状态栏（层高）+ 导航带窗（层高）+ 导航带常量；
        // 桌面自窗（带旗标，同层）与 gfx 遗留（不聚焦）不挡。
        let n = occluders_above(&t, 6, OcclSubject::Win(4), 800, 600, nav, &mut out);
        assert_eq!(n, 3);
        assert_eq!(out[0], gp::Rect { x: 0, y: 0, w: 800, h: 117 });
        assert_eq!(out[1], gp::Rect { x: 0, y: 556, w: 800, h: 44 });
        assert_eq!(out[2], nav.unwrap());
        // 桌面自窗聚焦而应用窗不聚焦：桌面仍不挡应用窗（gfx 遗留隐藏——否则它按表序
        // 平局律挡不聚焦的主体，混进这条断言）；别家 7 按平局律挡不聚焦的应用窗。
        let mut t2 = t;
        t2[0].flags = 0;
        t2[3].flags = VIS | DESK | FOC;
        t2[4].flags = VIS;
        let n = occluders_above(&t2, 6, OcclSubject::Win(4), 800, 600, None, &mut out);
        assert_eq!(n, 3); // 状态栏 + 别家 7 + 导航带窗
        assert_eq!(out[0], gp::Rect { x: 0, y: 0, w: 800, h: 117 });
        assert_eq!(out[1], gp::Rect { x: 0, y: 117, w: 800, h: 200 });
        assert_eq!(out[2], gp::Rect { x: 0, y: 556, w: 800, h: 44 });
        // 桌面自窗（下标 3）为主体：gfx 遗留与别家 7（同焦态表序靠前）、应用窗（聚焦）、
        // 状态栏与导航带窗（层高）都挡它；APP 主体再加导航带常量。
        let n = occluders_above(&t, 6, OcclSubject::Win(3), 800, 600, nav, &mut out);
        assert_eq!(n, 6);
        // 导航带窗（下标 5，SYSTEM 带旗标）为主体：同层同焦态表序靠前的状态栏挡它（几何
        // 不交，差集里无影响），APP 层的不挡。
        let n = occluders_above(&t, 6, OcclSubject::Win(5), 800, 600, nav, &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0], gp::Rect { x: 0, y: 0, w: 800, h: 117 });
        // 桌面壳的第二枚 APP 层带旗标窗（不是 desktop_self 认出的「桌面」那一枚——比如桌面壳
        // 的文件夹页/最近任务页）：一样是桌面壳自窗，不挡启动器整帧，也不按平局律挡应用窗。
        let mut t3 = [wm_entry_zero(); 7];
        t3[..6].copy_from_slice(&t);
        t3[4].flags = VIS; // 应用窗不聚焦（真桌面本来就是 VIS|DESK、不聚焦）
        t3[6] = wm_ent(6, gp::WM_LAYER_APP, VIS | DESK | FOC, 0, 117, 800, 483); // 第二枚桌面壳 APP 窗（聚焦）
        assert_eq!(desktop_self(&t3, 7, 800), (Some(1), Some(3))); // 桌面仍是下标 3
        let n = occluders_above(&t3, 7, OcclSubject::SysFace, 800, 600, None, &mut out);
        assert_eq!(n, 3); // gfx、别家 7、应用窗——第二枚桌面壳窗不在列
        let n = occluders_above(&t3, 7, OcclSubject::Win(4), 800, 600, nav, &mut out);
        // 不聚焦的应用窗之上：gfx 遗留与别家 7（同焦态表序靠前）、状态栏、导航带窗、导航带常量；
        // 聚焦的第二枚桌面壳窗（几何 (0,117,800,483)）不在列。
        assert_eq!(n, 5);
        assert!(!out[..n].contains(&gp::Rect { x: 0, y: 117, w: 800, h: 483 }));
        assert_eq!(fg_app_count(&t3, 7, None), Some(3)); // gfx + 别家 7 + 应用窗（第二枚桌面壳窗不算）
    }

    #[test]
    fn sysface_occluder_service_layer_flagged_window_still_blocks() {
        // 桌面旗标的「不挡启动器整帧」只施于 SYSTEM/APP 层的桌面壳自窗（启动器整帧自己画的块）。
        // 桌面壳经 WM_ROLE_SHELL 通道建的 SERVICE 层窗（输入法一类——wmd 按通道角色置旗标、不分
        // 层）是独立画面，层在系统壳之上：照 SERVICE 窗的规矩原样挡启动器整帧、含带行。高过
        // BAND_H_CAP 的窗不进带集、不会被重放——若被当成自窗放行，启动器每次整帧都会盖掉它。
        // 现网启动器只建 SYSTEM 与 APP 两层窗，这一形目前不可达——用例钉的是规则本身。
        let mut out = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::WM_WINDOWS_MAX + 1];
        let tf = table_flagged();
        let mut t = [wm_entry_zero(); 5];
        t[0] = tf[0];
        t[0].flags = 0; // gfx 遗留已退场
        t[1] = tf[1]; // 状态栏（带旗标）
        t[2] = tf[2]; // 桌面（带旗标）
        t[3] = tf[3]; // 应用窗（聚焦）
        t[4] = wm_ent(9, gp::WM_LAYER_SERVICE, VIS | DESK, 0, 300, 800, 400); // 桌面壳的服务层窗（带旗标）
        // SysFace 遮挡集：应用窗 + 服务层窗（裁回 fb 界：300+400 > 600）；状态栏、桌面不挡。
        let n = occluders_above(&t, 5, OcclSubject::SysFace, 800, 600, None, &mut out);
        assert_eq!(n, 2);
        let got: Vec<gp::Rect> = out[..n].to_vec();
        assert_eq!(got[0], gp::Rect { x: 0, y: 117, w: 800, h: 483 });
        assert_eq!(got[1], gp::Rect { x: 0, y: 300, w: 800, h: 300 });
        // 同一张表拿掉服务层窗上的旗标：遮挡集不变（旗标对 SERVICE 层不改变遮挡判定）。
        let mut t0 = t;
        t0[4].flags = VIS;
        let n0 = occluders_above(&t0, 5, OcclSubject::SysFace, 800, 600, None, &mut out);
        assert_eq!(&out[..n0].to_vec(), &got);
        // 服务层窗仍按层挡应用窗（Win 主体：应用窗之上只有它——状态栏被 Win 支路按层列入在先，这里
        // 用隐藏状态栏的表隔离出服务层窗一条）。
        let mut t1 = t;
        t1[1].flags = DESK; // 状态栏隐藏
        let n1 = occluders_above(&t1, 5, OcclSubject::Win(3), 800, 600, None, &mut out);
        assert_eq!(n1, 1);
        assert_eq!(out[0], gp::Rect { x: 0, y: 300, w: 800, h: 300 });
        // 桌面自窗对的认定不受服务层带旗标窗影响；服务层窗不计前台（只数 APP 层）。
        assert_eq!(desktop_self(&t, 5, 800), (Some(1), Some(2)));
        assert_eq!(fg_app_count(&t, 5, None), Some(1));
    }

    #[test]
    fn desktop_self_pair_and_failures() {
        // 正认：第一条顶条形 SYSTEM 窗 = 状态栏，下标 +1 的 APP 层项 = 桌面自窗
        // （gfxdemo 先建的 APP 窗在它之前，不被误认）。
        let t = table_prod();
        assert_eq!(desktop_self(&t, 4, 800), (Some(1), Some(2)));
        // 失效面 ①：状态栏后紧跟的不是 APP 层 → 桌面 None（此后桌面自窗按普通
        // APP 窗进 SysFace 遮挡集——桌面画不出来）。
        let mut t2 = table_prod();
        t2[2].layer = gp::WM_LAYER_SERVICE;
        assert_eq!(desktop_self(&t2, 4, 800), (Some(1), None));
        // 失效面 ②：状态栏几何不是「x==0 ∧ y==0 ∧ 整宽 ∧ h>0」→ 整对 None。
        // 四个条件各破一次。
        let mut tx = table_prod();
        tx[1].x = 1;
        assert_eq!(desktop_self(&tx, 4, 800), (None, None));
        let mut ty = table_prod();
        ty[1].y = 1;
        assert_eq!(desktop_self(&ty, 4, 800), (None, None));
        let mut tw = table_prod();
        tw[1].w = 600;
        assert_eq!(desktop_self(&tw, 4, 800), (None, None));
        let mut th = table_prod();
        th[1].h = 0;
        assert_eq!(desktop_self(&th, 4, 800), (None, None));
        // 同形的 SYSTEM 窗不是第一条时不被认（第一条才算——启动器建窗序）。
        let mut ts = table_prod();
        ts[0] = wm_ent(9, gp::WM_LAYER_SYSTEM, gp::WM_WIN_F_VISIBLE, 0, 0, 800, 40);
        assert_eq!(desktop_self(&ts, 4, 800), (Some(0), None)); // 下标 0 是 SYSTEM，下标 1 是状态栏（非 APP）→ 桌面 None
        // 空表 / count 截断。
        let empty: [gp::WmEntry; 0] = [];
        assert_eq!(desktop_self(&empty, 0, 800), (None, None));
        assert_eq!(desktop_self(&t, 2, 800), (Some(1), None)); // 只认到状态栏，桌面在 count 之外
    }

    #[test]
    fn fg_app_count_is_c3_truth() {
        // 可见 ∧ APP 层 ∧ 非桌面自窗 ∧ 几何非空：现网形里 gfxdemo 遗留窗与带焦点
        // 应用窗各算一个；隐藏 / 零面积 / 桌面自窗 / SYSTEM 层不算。
        let t = table_prod();
        assert_eq!(fg_app_count(&t, 4, Some(2)), Some(2));
        // 认不出桌面而表里又有可见 APP 窗 → None（真值未知：分不清桌面与应用）。
        assert_eq!(fg_app_count(&t, 4, None), None);
        let mut t2 = table_prod();
        t2[0].flags = 0; // gfxdemo 遗留窗隐藏
        t2[3].w = 0; // 应用窗被全覆盖（w=0）
        assert_eq!(fg_app_count(&t2, 4, Some(2)), Some(0));
        assert_eq!(fg_app_count(&t2, 4, None), None); // 桌面自窗还可见 → 仍未知
        t2[2].flags = 0; // 桌面自窗也隐藏：表里没有任何可见 APP 窗
        assert_eq!(fg_app_count(&t2, 4, None), Some(0)); // 与桌面无关，真值确定
        t2[0].flags = gp::WM_WIN_F_VISIBLE; // gfxdemo 遗留窗可见但零面积 → 不算
        t2[0].h = 0;
        assert_eq!(fg_app_count(&t2, 4, Some(2)), Some(0));
        t2[0].h = 483;
        assert_eq!(fg_app_count(&t2, 4, Some(2)), Some(1)); // 有面积了 → 算一个
        let mut t3 = table_prod();
        t3[3].layer = gp::WM_LAYER_SERVICE; // 非 APP 层不算
        assert_eq!(fg_app_count(&t3, 4, Some(2)), Some(1));
        let empty: [gp::WmEntry; 0] = [];
        assert_eq!(fg_app_count(&empty, 0, None), Some(0));
    }

    #[test]
    fn occluders_sysface_clip_by_apps_and_service_only() {
        // SysFace：除自窗对以外的可见 APP 窗与 SERVICE 窗都挡它；SYSTEM 层不挡
        // （启动器自己画状态栏——另一条非顶条形 SYSTEM 窗也不挡）；隐藏窗不挡；
        // 界外窗不列。
        let mut t = table_prod();
        let mut out = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::WM_WINDOWS_MAX + 1];
        let n = occluders_above(&t, 4, OcclSubject::SysFace, 800, 600, None, &mut out);
        // gfxdemo 遗留窗与应用窗同几何 → 两条（不去重，差集律不受影响）。
        assert_eq!(n, 2);
        assert_eq!(out[0], gp::Rect { x: 0, y: 117, w: 800, h: 483 });
        assert_eq!(out[1], gp::Rect { x: 0, y: 117, w: 800, h: 483 });
        // 加一条 SERVICE 软键盘窗（底部 200px）与一条隐藏 APP 窗。
        let mut t2 = [wm_entry_zero(); 6];
        t2[..4].copy_from_slice(&t);
        t2[4] = wm_ent(5, gp::WM_LAYER_SERVICE, gp::WM_WIN_F_VISIBLE, 0, 400, 800, 200);
        t2[5] = wm_ent(6, gp::WM_LAYER_APP, 0, 0, 117, 800, 483); // 隐藏 APP 窗
        let n = occluders_above(&t2, 6, OcclSubject::SysFace, 800, 600, None, &mut out);
        assert_eq!(n, 3);
        assert_eq!(out[2], gp::Rect { x: 0, y: 400, w: 800, h: 200 });
        t2[0].flags = 0; // gfxdemo 遗留窗隐藏 → 不挡
        let n = occluders_above(&t2, 6, OcclSubject::SysFace, 800, 600, None, &mut out);
        assert_eq!(n, 2);
        // 另一条 SYSTEM 层窗（非顶条形的对话框形）不挡启动器。
        let mut t3 = [wm_entry_zero(); 5];
        t3[..4].copy_from_slice(&t);
        t3[4] = wm_ent(7, gp::WM_LAYER_SYSTEM, gp::WM_WIN_F_VISIBLE, 100, 50, 200, 100);
        let n = occluders_above(&t3, 5, OcclSubject::SysFace, 800, 600, None, &mut out);
        assert_eq!(n, 2);
        // 空表 → 零遮挡（启动器整帧照画）。
        let empty: [gp::WmEntry; 0] = [];
        assert_eq!(occluders_above(&empty, 0, OcclSubject::SysFace, 800, 600, None, &mut out), 0);
        let _ = &mut t;
    }

    #[test]
    fn occluders_compat_sees_bands_only() {
        // Compat：全部可见 SYSTEM/SERVICE 窗；APP 窗不挡（兼容档在 APP 层顶）。
        let mut t = table_prod();
        let mut out = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::WM_WINDOWS_MAX + 1];
        let n = occluders_above(&t, 4, OcclSubject::Compat, 800, 600, None, &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0], gp::Rect { x: 0, y: 0, w: 800, h: 117 });
        t[1].flags = 0; // 状态栏隐藏 → 零遮挡
        assert_eq!(occluders_above(&t, 4, OcclSubject::Compat, 800, 600, None, &mut out), 0);
    }

    #[test]
    fn occluders_win_order_layers_z_focus_table_and_desk() {
        // 带窗提交：层高者挡、同层 z 高者挡、同层同 z 聚焦者挡、同层同 z 同焦态
        // 表序靠前者挡；桌面自窗恒不挡 APP 层窗；APP 层主体另加导航带常量。
        let mut out = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::WM_WINDOWS_MAX + 1];
        let nav = Some(gp::Rect { x: 0, y: 556, w: 800, h: 44 });
        // 主体 = 应用窗（下标 3，聚焦）：被状态栏（层高）挡 + 导航带；桌面自窗
        // 与 gfxdemo 遗留窗（同层同 z 但不聚焦）不挡。
        let t = table_prod();
        let n = occluders_above(&t, 4, OcclSubject::Win(3), 800, 600, nav, &mut out);
        assert_eq!(n, 2);
        assert_eq!(out[0], gp::Rect { x: 0, y: 0, w: 800, h: 117 });
        assert_eq!(out[1], nav.unwrap());
        // 主体 = 桌面自窗（下标 2，不聚焦）：应用窗（聚焦）挡它 + 状态栏 + 导航带；
        // gfxdemo 遗留窗（下标 0，同层同 z 同焦态、表序靠前）按输入面平局律也挡它。
        let n = occluders_above(&t, 4, OcclSubject::Win(2), 800, 600, nav, &mut out);
        assert_eq!(n, 4);
        assert_eq!(out[0], gp::Rect { x: 0, y: 117, w: 800, h: 483 });
        assert_eq!(out[1], gp::Rect { x: 0, y: 0, w: 800, h: 117 });
        assert_eq!(out[2], gp::Rect { x: 0, y: 117, w: 800, h: 483 });
        assert_eq!(out[3], nav.unwrap());
        // 同层 z：应用窗 z=5 → 不被 z=0 的聚焦桌面对手按 z 规则挡。
        let mut t2 = table_prod();
        t2[3].z = 5;
        t2[3].flags = gp::WM_WIN_F_VISIBLE; // 不聚焦但 z 高
        let n = occluders_above(&t2, 4, OcclSubject::Win(2), 800, 600, nav, &mut out);
        // 桌面自窗之上只剩应用窗（z 高）+ 状态栏 + 导航带；gfxdemo 遗留窗 z=0
        // 同层同 z：桌面与遗留窗都不聚焦 → 表序靠前（0）挡。
        assert_eq!(n, 4);
        // 主体 = 状态栏（SYSTEM，下标 1）：SERVICE 之外的都不挡；APP 主体才加导航带。
        t2[1].flags = gp::WM_WIN_F_VISIBLE;
        let n = occluders_above(&t2, 4, OcclSubject::Win(1), 800, 600, nav, &mut out);
        assert_eq!(n, 0);
        // 下标越界 → 零遮挡（调用方按 Hidden/Unknown 先拦，防御）。
        assert_eq!(occluders_above(&t2, 4, OcclSubject::Win(9), 800, 600, nav, &mut out), 0);
        // 界外窗：应用窗整体在 fb 外 → 不列。
        let mut t3 = table_prod();
        t3[3].x = 900;
        let n = occluders_above(&t3, 4, OcclSubject::Win(2), 800, 600, None, &mut out);
        assert_eq!(n, 2); // 状态栏 + gfxdemo 遗留窗
        // 桌面自窗恒不挡 APP 主体——即使桌面聚焦而主体不聚焦（否则聚焦规则会
        // 把桌面判到主体之上）：桌面几何改成 (0,117,800,200) 以便辨认；gfxdemo
        // 遗留窗隐藏（否则它按表序平局律挡不聚焦的主体，混进这条断言）。
        let mut t4 = table_prod();
        t4[0].flags = 0;
        t4[2] = wm_ent(3, gp::WM_LAYER_APP, gp::WM_WIN_F_VISIBLE | gp::WM_WIN_F_FOCUSED, 0, 117, 800, 200);
        t4[3].flags = gp::WM_WIN_F_VISIBLE; // 应用窗不聚焦
        let n = occluders_above(&t4, 4, OcclSubject::Win(3), 800, 600, nav, &mut out);
        assert_eq!(n, 2); // 状态栏 + 导航带；桌面（聚焦）不在列
        assert_eq!(out[0], gp::Rect { x: 0, y: 0, w: 800, h: 117 });
        assert_eq!(out[1], nav.unwrap());
        // 上方窗隐藏 → 不挡：状态栏隐藏后应用窗之上只剩导航带。
        let mut t5 = table_prod();
        t5[1].flags = 0;
        let n = occluders_above(&t5, 4, OcclSubject::Win(3), 800, 600, nav, &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0], nav.unwrap());
        // 界外窗：x 整体在 fb 外的 SYSTEM 窗也不列。
        let mut t6 = table_prod();
        t6[1].x = 900;
        t6[1].w = 100;
        let n = occluders_above(&t6, 4, OcclSubject::Win(3), 800, 600, nav, &mut out);
        assert_eq!(n, 1);
    }

    #[test]
    fn rects_minus_shapes() {
        // 空集 / 全遮 / 部分遮 / 越界 / 多遮挡 / 越帽。
        let mut out = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; CLIP_OUT_MAX];
        let full = [gp::Rect { x: 0, y: 0, w: 800, h: 600 }];
        // ① 空集：src 空 → 0；occ 空 → 原样（裁回界内）。
        assert_eq!(rects_minus(&[], &[], 800, 600, &mut out), (0, false));
        assert_eq!(rects_minus(&full, &[], 800, 600, &mut out), (1, false));
        assert_eq!(out[0], full[0]);
        // ② 全遮：遮挡盖满 → 0 片。
        let occ_all = [gp::Rect { x: 0, y: 0, w: 800, h: 600 }];
        assert_eq!(rects_minus(&full, &occ_all, 800, 600, &mut out), (0, false));
        // ③ 部分遮（现网形）：整帧减应用窗 (0,117,800,483) → 上带 (0,0,800,117)
        //    + 下带 (0,600,800,0) 被丢 + 左右零宽 → 恰 1 片。
        let app = [gp::Rect { x: 0, y: 117, w: 800, h: 483 }];
        assert_eq!(rects_minus(&full, &app, 800, 600, &mut out), (1, false));
        assert_eq!(out[0], gp::Rect { x: 0, y: 0, w: 800, h: 117 });
        // ④ 遮挡在中间：四条带都非空 → 4 片，逐片坐标与面积都对（片序 = 上、下、
        //    左、右；下带的 y 必须是遮挡下沿 250 而不是上沿 100）。
        let mid = [gp::Rect { x: 100, y: 100, w: 200, h: 150 }];
        let (n, of) = rects_minus(&full, &mid, 800, 600, &mut out);
        assert_eq!((n, of), (4, false));
        assert_eq!(out[0], gp::Rect { x: 0, y: 0, w: 800, h: 100 }); // 上带
        assert_eq!(out[1], gp::Rect { x: 0, y: 250, w: 800, h: 350 }); // 下带
        assert_eq!(out[2], gp::Rect { x: 0, y: 100, w: 100, h: 150 }); // 左带
        assert_eq!(out[3], gp::Rect { x: 300, y: 100, w: 500, h: 150 }); // 右带
        let area: u32 = out[..n].iter().map(|r| r.w * r.h).sum();
        assert_eq!(area, 800 * 600 - 200 * 150);
        // 左带宽度恰到遮挡左沿 100、右带从遮挡右沿 300 起（各差 1 都抓）。
        assert_eq!(out[2].x + out[2].w, 100);
        assert_eq!(out[3].x, 300);
        // ⑤ 越界 src 裁回界内；整体界外丢弃；零面积丢弃。
        let src = [
            gp::Rect { x: 700, y: 500, w: u32::MAX, h: u32::MAX }, // → (700,500,100,100)
            gp::Rect { x: 900, y: 0, w: 10, h: 10 },            // 界外
            gp::Rect { x: 10, y: 10, w: 0, h: 5 },              // 零面积
        ];
        let (n, of) = rects_minus(&src, &[], 800, 600, &mut out);
        assert_eq!((n, of), (1, false));
        assert_eq!(out[0], gp::Rect { x: 700, y: 500, w: 100, h: 100 });
        // ⑥ 多遮挡：两块并排的整高竖条 → 整帧只剩中缝 1 片 (400,0,100,600)（两
        //    竖条之外的区域已被各自那一块裁空）。
        let two = [
            gp::Rect { x: 0, y: 0, w: 400, h: 600 },
            gp::Rect { x: 500, y: 0, w: 300, h: 600 },
        ];
        let (n, of) = rects_minus(&full, &two, 800, 600, &mut out);
        assert_eq!((n, of), (1, false));
        assert_eq!(out[0], gp::Rect { x: 400, y: 0, w: 100, h: 600 });
        // ⑦ 带 AVOID_SYS 的内容带窗（WinApp 主体先裁到自窗 0,117,800,483，再减
        //    状态栏不交、减导航带 (0,556,800,44) → 1 片 (0,117,800,439)。
        let own = [gp::Rect { x: 0, y: 117, w: 800, h: 483 }];
        let occ = [
            gp::Rect { x: 0, y: 0, w: 800, h: 117 },
            gp::Rect { x: 0, y: 556, w: 800, h: 44 },
        ];
        let (n, of) = rects_minus(&own, &occ, 800, 600, &mut out);
        assert_eq!((n, of), (1, false));
        assert_eq!(out[0], gp::Rect { x: 0, y: 117, w: 800, h: 439 });
        // ⑧ 越帽：8 条 damage × 每条被切成 4 片 = 32 恰帽；每条 5 片 = 40 越帽
        //    （余片丢弃并置位）。竖条宽 50：x=100/250/400 三条 → 每条 damage 余
        //    4 条竖带；再加 x=550 → 5 条竖带。
        let mut src8 = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; 8];
        for (i, r) in src8.iter_mut().enumerate() {
            *r = gp::Rect { x: 0, y: i as u32 * 75, w: 800, h: 75 };
        }
        let col = |x: u32| gp::Rect { x, y: 0, w: 50, h: 600 };
        let cols3 = [col(100), col(250), col(400)];
        let (n, of) = rects_minus(&src8, &cols3, 800, 600, &mut out);
        assert_eq!((n, of), (CLIP_OUT_MAX, false));
        let cols4 = [col(100), col(250), col(400), col(550)];
        let (n, of) = rects_minus(&src8, &cols4, 800, 600, &mut out);
        assert_eq!((n, of), (CLIP_OUT_MAX, true));
        // 单条 damage 被 15 根交错窄条（宽 20，间距 50）切成 16 条竖带——仍在
        // 帽内（工作集帽 32）。
        let mut occ15 = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; 15];
        for (i, r) in occ15.iter_mut().enumerate() {
            *r = gp::Rect { x: i as u32 * 50 + 10, y: 0, w: 20, h: 600 };
        }
        let (n, of) = rects_minus(&full, &occ15, 800, 600, &mut out);
        assert_eq!((n, of), (16, false));
    }

    #[test]
    fn point_in_any_bands() {
        // 带内点判定：半开区间、count 截断、空集恒 false。
        let bands = [gp::Rect { x: 0, y: 0, w: 800, h: 117 }, gp::Rect { x: 0, y: 556, w: 800, h: 44 }];
        assert!(point_in_any(&bands, 2, 100, 0));
        assert!(point_in_any(&bands, 2, 100, 116));
        assert!(!point_in_any(&bands, 2, 100, 117)); // 半开：下沿不算
        assert!(point_in_any(&bands, 2, 799, 599));
        assert!(!point_in_any(&bands, 1, 400, 570)); // 只认前 1 条
        assert!(!point_in_any(&bands, 0, 100, 0));
        assert!(!point_in_any(&bands, 2, 800, 0)); // 右沿外
    }

    // —— plan_targets（目标集推导单源：带行归属 / 呈现拍复查 / 四档几何）——

    fn rc(x: u32, y: u32, w: u32, h: u32) -> gp::Rect {
        gp::Rect { x, y, w, h }
    }
    const STATUS_800: gp::Rect = gp::Rect { x: 0, y: 0, w: 800, h: 117 };
    const NAV_800: gp::Rect = gp::Rect { x: 0, y: 556, w: 800, h: 44 };
    const FULL_800: gp::Rect = gp::Rect { x: 0, y: 0, w: 800, h: 600 };

    #[test]
    fn plan_targets_sysface_bands_stay_with_launcher() {
        // 带行归属：应用窗在前台时启动器整帧 = 状态栏带 + 导航带两片（应用窗
        // AVOID_SYS 后的几何伸到屏底、把导航带也圈进去——启动器的导航带行仍
        // 要写得出）。
        let mut sc = ClipScratch::new();
        let mut out = [rc(0, 0, 0, 0); CLIP_OUT_MAX];
        let bands = [STATUS_800, NAV_800];
        let t = table_prod();
        let p = plan_targets(SurfaceClass::SysFace, SYS_SURFACE_ID, &[FULL_800], &t, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.class, p.own, p.final_n, p.overflow), (SurfaceClass::SysFace, None, 2, false));
        assert_eq!(out[0], STATUS_800);
        assert_eq!(out[1], NAV_800);
        assert_eq!(p.occ_n, 2); // gfxdemo 遗留窗与应用窗各一片（都已减去带集）
        assert_eq!(p.occ0, rc(0, 117, 800, 439));
        // 应用窗不带 AVOID_SYS（整屏 (0,0,800,600) 盖到状态栏上）：启动器仍写得出
        // 两条带——时钟不冻结；应用窗自己那帧见 plan_targets_win_*。
        let mut t2 = table_prod();
        t2[0].flags = 0;
        t2[3] = wm_ent(4, gp::WM_LAYER_APP, gp::WM_WIN_F_VISIBLE | gp::WM_WIN_F_FOCUSED, 0, 0, 800, 600);
        let p = plan_targets(SurfaceClass::SysFace, SYS_SURFACE_ID, &[FULL_800], &t2, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n, p.occ_n, p.occ0), (2, 1, rc(0, 117, 800, 439)));
        assert_eq!(out[0], STATUS_800);
        assert_eq!(out[1], NAV_800);
        // SERVICE 软键盘（底部 200px）盖住导航带：导航带行归它，启动器只剩状态栏。
        let mut t3 = [wm_entry_zero(); 5];
        t3[..4].copy_from_slice(&t);
        t3[4] = wm_ent(5, gp::WM_LAYER_SERVICE, gp::WM_WIN_F_VISIBLE, 0, 400, 800, 200);
        let p = plan_targets(SurfaceClass::SysFace, SYS_SURFACE_ID, &[FULL_800], &t3, 5, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n, p.occ_n), (1, 3));
        assert_eq!(out[0], STATUS_800);
        // 没有应用在前台（只剩启动器自窗对）：整帧照画。
        let t4 = [wm_entry_zero(), t[1], t[2], wm_entry_zero()];
        let p = plan_targets(SurfaceClass::SysFace, SYS_SURFACE_ID, &[FULL_800], &t4, 3, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n, p.occ_n), (1, 0));
        assert_eq!(out[0], FULL_800);
        // 小窗 (100,320,300,200)：整帧减它 → 上、下、左、右四片，带不受影响。
        let mut t5 = table_prod();
        t5[0].flags = 0;
        t5[3] = wm_ent(4, gp::WM_LAYER_APP, gp::WM_WIN_F_VISIBLE | gp::WM_WIN_F_FOCUSED, 100, 320, 300, 200);
        let p = plan_targets(SurfaceClass::SysFace, SYS_SURFACE_ID, &[FULL_800], &t5, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n, p.overflow), (4, false));
        assert_eq!(out[0], rc(0, 0, 800, 320));
        assert_eq!(out[1], rc(0, 520, 800, 80));
        assert_eq!(out[2], rc(0, 320, 100, 200));
        assert_eq!(out[3], rc(400, 320, 400, 200));
        let area: u32 = out[..4].iter().map(|r| r.w * r.h).sum();
        assert_eq!(area, 800 * 600 - 300 * 200);
        // 应用窗压在状态栏带的一部分上（(0,0,800,300) 不带 AVOID_SYS）：它减带集
        // 后只剩 (0,117,800,183)，启动器照写状态栏。
        let mut t6 = table_prod();
        t6[0].flags = 0;
        t6[3] = wm_ent(4, gp::WM_LAYER_APP, gp::WM_WIN_F_VISIBLE | gp::WM_WIN_F_FOCUSED, 0, 0, 800, 300);
        let p = plan_targets(SurfaceClass::SysFace, SYS_SURFACE_ID, &[FULL_800], &t6, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n, p.occ_n, p.occ0), (2, 1, rc(0, 117, 800, 183)));
        assert_eq!(out[0], STATUS_800);
        assert_eq!(out[1], rc(0, 300, 800, 300));
        // damage 形（非整帧）同样成立：一条压过应用窗的 damage 被裁到带行。
        let dmg = [rc(0, 100, 800, 400)];
        let p = plan_targets(SurfaceClass::SysFace, SYS_SURFACE_ID, &dmg, &t, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!(p.final_n, 1);
        assert_eq!(out[0], rc(0, 100, 800, 17)); // 只剩状态栏带内 y∈[100,117)
    }

    #[test]
    fn plan_targets_win_own_clip_and_recheck() {
        let mut sc = ClipScratch::new();
        let mut out = [rc(0, 0, 0, 0); CLIP_OUT_MAX];
        let bands = [STATUS_800, NAV_800];
        let t = table_prod();
        // AVOID_SYS 内容带窗 (0,117,800,483)：整帧提交裁到自窗，再减状态栏（不交）
        // 与导航带 → (0,117,800,439)。
        let p = plan_targets(SurfaceClass::WinApp, 4, &[FULL_800], &t, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.class, p.own, p.final_n, p.overflow), (SurfaceClass::WinApp, Some(3), 1, false));
        assert_eq!(out[0], rc(0, 117, 800, 439));
        assert_eq!((p.occ_n, p.occ0), (2, STATUS_800));
        // 不带 AVOID_SYS 的整屏窗：自窗 (0,0,800,600)，仍被状态栏窗与导航带裁掉
        // 带行——应用盖不住带。
        let mut t2 = table_prod();
        t2[3] = wm_ent(4, gp::WM_LAYER_APP, gp::WM_WIN_F_VISIBLE | gp::WM_WIN_F_FOCUSED, 0, 0, 800, 600);
        let p = plan_targets(SurfaceClass::WinApp, 4, &[FULL_800], &t2, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n), 1);
        assert_eq!(out[0], rc(0, 117, 800, 439));
        // damage 伸出窗外的部分不上屏：整帧 + 一小块 (100,100,50,50) → 自窗裁剪后
        // 小块只剩 y∈[117,150) 的 33 行。
        let dmg = [FULL_800, rc(100, 100, 50, 50)];
        let p = plan_targets(SurfaceClass::WinApp, 4, &dmg, &t, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!(p.final_n, 2);
        assert_eq!(out[0], rc(0, 117, 800, 439));
        assert_eq!(out[1], rc(100, 117, 50, 33));
        // 呈现拍复查（契约 C6 竞态 closure）：入途拍分类 WinApp，呈现拍窗已摘
        // （表里只剩 3 项）→ 按Hidden 空集呈现，不拿原始 damage 上屏。
        let p = plan_targets(SurfaceClass::WinApp, 4, &[FULL_800], &t, 3, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.class, p.own, p.final_n), (SurfaceClass::Hidden, None, 0));
        // 呈现拍窗被隐藏 → 同样空集。
        let mut t3 = table_prod();
        t3[3].flags = 0;
        let p = plan_targets(SurfaceClass::WinApp, 4, &[FULL_800], &t3, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.class, p.own, p.final_n), (SurfaceClass::Hidden, None, 0));
        // 带窗帧的 damage 全在窗外 → 空集（但分类仍是 WinApp）。
        let p = plan_targets(SurfaceClass::WinApp, 4, &[rc(0, 0, 800, 50)], &t, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.class, p.own, p.final_n), (SurfaceClass::WinApp, Some(3), 0));
        // 没有 fallback 底带（band_bot=0）：APP 主体只减状态栏窗。
        let p = plan_targets(SurfaceClass::WinApp, 4, &[FULL_800], &t, 4, 800, 600, 44, 0, &[STATUS_800], &mut sc, &mut out);
        assert_eq!((p.final_n, p.occ_n), (1, 1));
        assert_eq!(out[0], rc(0, 117, 800, 483));
        // 小窗主体 (100,320,300,200)（不压带）：整帧提交只画自窗那一块；遮挡集
        // 仍是状态栏窗 + 导航带两条（不与小窗相交，裁后仍 1 片）。
        let mut t4 = table_prod();
        t4[3] = wm_ent(4, gp::WM_LAYER_APP, gp::WM_WIN_F_VISIBLE | gp::WM_WIN_F_FOCUSED, 100, 320, 300, 200);
        let p = plan_targets(SurfaceClass::WinApp, 4, &[FULL_800], &t4, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.class, p.own, p.final_n, p.occ_n), (SurfaceClass::WinApp, Some(3), 1, 2));
        assert_eq!(out[0], rc(100, 320, 300, 200));
        // 自窗有一部分在 fb 外（x=700,w=300 → 有效 100 宽）：只画界内那段。
        t4[3] = wm_ent(4, gp::WM_LAYER_APP, gp::WM_WIN_F_VISIBLE | gp::WM_WIN_F_FOCUSED, 700, 320, 300, 200);
        let p = plan_targets(SurfaceClass::WinApp, 4, &[FULL_800], &t4, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n, p.occ_n), (1, 2));
        assert_eq!(out[0], rc(700, 320, 100, 200));
        // WinBand：状态栏窗以 wid=2 提交整帧 → 只画自窗 (0,0,800,117)。
        let p = plan_targets(SurfaceClass::WinBand, 2, &[FULL_800], &t, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.class, p.own, p.final_n, p.occ_n), (SurfaceClass::WinBand, Some(1), 1, 0));
        assert_eq!(out[0], STATUS_800);
    }

    #[test]
    fn plan_targets_flag_path_with_nav_band_window() {
        // 旗标路 + 导航带窗在表（简报 S4：启动器给导航带建 SYSTEM 层窗——apps 车道落地后
        // 的形）：带集里导航带是窗口带（fallback 底带与它重叠、自然退役）；应用窗有效几何
        // (0,117,800,439) 从此不含导航带。
        let mut sc = ClipScratch::new();
        let mut out = [rc(0, 0, 0, 0); CLIP_OUT_MAX];
        let mut t = [wm_entry_zero(); 5];
        let tf = table_flagged();
        t[0] = tf[0];
        t[0].flags = 0; // gfx 遗留已退场
        t[1] = tf[1]; // 状态栏（带旗标）
        t[2] = tf[2]; // 桌面自窗（带旗标）
        t[3] = tf[3]; // 应用窗（不带旗标）
        t[3].h = 439; // AVOID_SYS 减去状态栏与导航带两枚 SYSTEM 窗后的有效几何
        t[4] = wm_ent(5, gp::WM_LAYER_SYSTEM, VIS | DESK, 0, 556, 800, 44); // 导航带窗（带旗标）
        // 带集：两条窗口带，fallback 底带与导航带窗重叠 → 退役（第 4 槽空）。
        let (bands_plan, warn, total) = plan_bands(&t, 5, 800, 600, 44);
        assert_eq!((total, warn), (2, [false; BAND_SLOTS]));
        assert_eq!(bands_plan[0].map(|b| b.rect), Some(STATUS_800));
        assert_eq!(bands_plan[1].map(|b| b.rect), Some(NAV_800));
        assert!(bands_plan[3].is_none());
        let bands = [STATUS_800, NAV_800];
        // 启动器整帧：被应用窗裁掉内容带，只剩状态栏与导航带两片。
        let p = plan_targets(SurfaceClass::SysFace, SYS_SURFACE_ID, &[FULL_800], &t, 5, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n, p.occ_n, p.overflow), (2, 1, false));
        assert_eq!(out[0], STATUS_800);
        assert_eq!(out[1], NAV_800);
        // 应用帧：裁到自窗 (0,117,800,439)，遮挡集是状态栏、导航带窗、导航带常量三条（都不
        // 与自窗相交）→ 1 片。
        let p = plan_targets(SurfaceClass::WinApp, 4, &[FULL_800], &t, 5, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.class, p.own, p.final_n, p.occ_n), (SurfaceClass::WinApp, Some(3), 1, 3));
        assert_eq!(out[0], rc(0, 117, 800, 439));
        // 桌面自窗若以自己的 wid 提交：裁到自窗 (0,117,800,483)，被应用窗（聚焦）与导航带窗
        // （层高）裁光——桌面上不了应用的面。
        let p = plan_targets(SurfaceClass::WinApp, 3, &[FULL_800], &t, 5, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n, p.occ_n), (0, 4));
        // 导航带窗以自己的 wid 提交（WinBand）：只画自窗 (0,556,800,44)。
        let p = plan_targets(SurfaceClass::WinBand, 5, &[FULL_800], &t, 5, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.class, p.own, p.final_n), (SurfaceClass::WinBand, Some(4), 1));
        assert_eq!(out[0], NAV_800);
        // 应用窗没带 AVOID_SYS（整屏 (0,0,800,600)）盖到两条带上：它自己那帧仍被状态栏窗与
        // 导航带窗裁掉带行 → (0,117,800,439)；启动器整帧仍写得出两条带（旗标路：桌面与
        // 导航带窗都不挡启动器）。
        let mut t2 = t;
        t2[3] = wm_ent(4, gp::WM_LAYER_APP, VIS | FOC, 0, 0, 800, 600);
        let p = plan_targets(SurfaceClass::WinApp, 4, &[FULL_800], &t2, 5, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n, p.occ_n), (1, 3));
        assert_eq!(out[0], rc(0, 117, 800, 439));
        let p = plan_targets(SurfaceClass::SysFace, SYS_SURFACE_ID, &[FULL_800], &t2, 5, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n, p.occ_n, p.occ0), (2, 1, rc(0, 117, 800, 439)));
        assert_eq!(out[0], STATUS_800);
        assert_eq!(out[1], NAV_800);
    }

    #[test]
    fn plan_targets_service_layer_flagged_window_cuts_launcher_frame_with_band_rows() {
        // 桌面壳的 SERVICE 层带旗标窗（输入法形，高 400 > BAND_H_CAP——不进带集、不被重放）照
        // SERVICE 窗的规矩挡启动器整帧：与它重叠的带行（导航带 556..600）也不画；应用窗照旧被
        // 它按层挡。对照（没有这枚窗）：启动器整帧写出状态栏与导航带两片。
        let mut sc = ClipScratch::new();
        let mut out = [rc(0, 0, 0, 0); CLIP_OUT_MAX];
        let mut t = [wm_entry_zero(); 5];
        let tf = table_flagged();
        t[0] = tf[0];
        t[0].flags = 0; // gfx 遗留已退场
        t[1] = tf[1]; // 状态栏（带旗标）
        t[2] = tf[2]; // 桌面自窗（带旗标）
        t[3] = tf[3]; // 应用窗（聚焦）
        t[3].h = 439; // AVOID_SYS 减去状态栏与导航带之后的有效几何
        t[4] = wm_ent(9, gp::WM_LAYER_SERVICE, VIS | DESK, 0, 300, 800, 400); // 桌面壳的服务层窗（带旗标）
        // 带集：只有状态栏窗是窗口带（服务层窗高超帽——第 2 个候选被拒、warn[1]）；fallback 底带照建。
        let (bands_plan, warn, total) = plan_bands(&t, 5, 800, 600, 44);
        assert_eq!((total, warn), (2, [false, true, false, false]));
        assert_eq!(bands_plan[0].map(|b| b.rect), Some(STATUS_800));
        assert!(bands_plan[3].unwrap().fallback);
        let bands = [STATUS_800, NAV_800];
        // 启动器整帧：应用窗减带集得 (0,117,800,439)；服务层窗原样 (0,300,800,300)——导航带行被它
        // 盖掉不画，只剩状态栏一片。
        let p = plan_targets(SurfaceClass::SysFace, SYS_SURFACE_ID, &[FULL_800], &t, 5, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n, p.occ_n, p.occ0), (1, 2, rc(0, 117, 800, 439)));
        assert_eq!(out[0], STATUS_800);
        // 对照：拿掉服务层窗——状态栏与导航带两片。
        let p = plan_targets(SurfaceClass::SysFace, SYS_SURFACE_ID, &[FULL_800], &t, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n, p.occ_n), (2, 1));
        assert_eq!(out[0], STATUS_800);
        assert_eq!(out[1], NAV_800);
        // 应用帧：裁到自窗 (0,117,800,439)，再被服务层窗裁掉 300 行以下 → (0,117,800,183)。
        let p = plan_targets(SurfaceClass::WinApp, 4, &[FULL_800], &t, 5, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.class, p.own, p.final_n, p.occ_n), (SurfaceClass::WinApp, Some(3), 1, 3));
        assert_eq!(out[0], rc(0, 117, 800, 183));
    }

    #[test]
    fn plan_targets_compat_hidden_internal() {
        let mut sc = ClipScratch::new();
        let mut out = [rc(0, 0, 0, 0); CLIP_OUT_MAX];
        let bands = [STATUS_800, NAV_800];
        let t = table_prod();
        // 兼容档：先 Y 裁带 (44,44) → (0,44,800,512)，再减状态栏窗 → (0,117,800,439)。
        let p = plan_targets(SurfaceClass::AppCompat, 0, &[FULL_800], &t, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.class, p.final_n, p.occ_n), (SurfaceClass::AppCompat, 1, 1));
        assert_eq!(out[0], rc(0, 117, 800, 439));
        // 空表（wm 面未接入）：只剩 Y 裁带。
        let p = plan_targets(SurfaceClass::AppCompat, 0, &[FULL_800], &[], 0, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n, p.occ_n), (1, 0));
        assert_eq!(out[0], rc(0, 44, 800, 512));
        // Hidden / Unknown：空集。
        for c in [SurfaceClass::Hidden, SurfaceClass::Unknown] {
            let p = plan_targets(c, 4, &[FULL_800], &t, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
            assert_eq!((p.class, p.final_n), (c, 0));
        }
        // InternalRefresh（P5 COMMIT 面）：不裁，只裁回 fb 界。
        let p = plan_targets(SurfaceClass::InternalRefresh, u32::MAX, &[rc(700, 500, u32::MAX, u32::MAX)], &t, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!((p.final_n, p.occ_n, p.overflow), (1, 0, false));
        assert_eq!(out[0], rc(700, 500, 100, 100));
        // 空 targets → 空集。
        let p = plan_targets(SurfaceClass::SysFace, SYS_SURFACE_ID, &[], &t, 4, 800, 600, 44, 44, &bands, &mut sc, &mut out);
        assert_eq!(p.final_n, 0);
    }

    #[test]
    fn plan_bands_filters_and_caps() {
        // 选取门四连（SPEC-batchB §5 矩阵 2）：vis 过滤、层过滤（APP 不带化）、
        // 高帽（780px softimed 形态 → 拒 + warn[候选序 0]）、宽帽（w>fb_w →
        // 拒 + warn[候选序 1]）、全界外（rect∩fb=∅ → 静默跳零 warn）。band_bot=0
        // 隔离 fallback 面。
        let entries = [
            wm_ent(1, gp::WM_LAYER_SERVICE, 0, 0, 0, 800, 44),               // !vis：跳
            wm_ent(2, gp::WM_LAYER_APP, gp::WM_WIN_F_VISIBLE, 0, 0, 800, 100), // APP 层：跳
            wm_ent(3, gp::WM_LAYER_SERVICE, gp::WM_WIN_F_VISIBLE, 0, 0, 800, 780), // 高超帽
            wm_ent(4, gp::WM_LAYER_SYSTEM, gp::WM_WIN_F_VISIBLE, 0, 0, 900, 100), // 宽超 fb_w
            wm_ent(5, gp::WM_LAYER_SYSTEM, gp::WM_WIN_F_VISIBLE, 900, 0, 100, 100), // 全界外
        ];
        let (bands, warn, n) = plan_bands(&entries, 5, 800, 600, 0);
        assert_eq!(bands, [None; BAND_SLOTS]);
        assert_eq!(n, 0);
        assert_eq!(warn, [true, true, false, false]); // 界外/过滤不算候选
        // 正选：两窗依快照序占槽 0/1；触底带窗与 fallback 重叠 → 第 4 槽退役。
        let entries = [
            wm_ent(6, gp::WM_LAYER_SERVICE, gp::WM_WIN_F_VISIBLE, 0, 0, 800, 44),
            wm_ent(7, gp::WM_LAYER_SYSTEM, gp::WM_WIN_F_VISIBLE, 0, 556, 800, 44),
        ];
        let (bands, warn, n) = plan_bands(&entries, 2, 800, 600, 44);
        assert_eq!(warn, [false; BAND_SLOTS]);
        assert_eq!(n, 2);
        assert_eq!(bands[0].unwrap().rect, gp::Rect { x: 0, y: 0, w: 800, h: 44 });
        assert_eq!(bands[0].unwrap().layer, gp::WM_LAYER_SERVICE);
        assert!(!bands[0].unwrap().fallback);
        assert_eq!(bands[1].unwrap().rect, gp::Rect { x: 0, y: 556, w: 800, h: 44 });
        assert!(bands[3].is_none()); // 窗带 y 556..600 ∩ fallback 556..600 非空
    }

    #[test]
    fn plan_bands_overflow_truncates() {
        // 超 3 带截断：4 形态合格候选只取快照序前 3，warn[3] 置位（SPEC-batchB
        // §5 矩阵 2；band_bot=0 隔离 fallback）。
        let entries = [
            wm_ent(1, gp::WM_LAYER_SYSTEM, gp::WM_WIN_F_VISIBLE, 0, 0, 400, 40),
            wm_ent(2, gp::WM_LAYER_SERVICE, gp::WM_WIN_F_VISIBLE, 400, 0, 400, 40),
            wm_ent(3, gp::WM_LAYER_SYSTEM, gp::WM_WIN_F_VISIBLE, 0, 40, 400, 40),
            wm_ent(4, gp::WM_LAYER_SERVICE, gp::WM_WIN_F_VISIBLE, 400, 40, 400, 40),
        ];
        let (bands, warn, n) = plan_bands(&entries, 4, 800, 600, 0);
        assert_eq!(n, 3);
        assert_eq!(bands[0].unwrap().layer, gp::WM_LAYER_SYSTEM);
        assert_eq!(bands[1].unwrap().layer, gp::WM_LAYER_SERVICE);
        assert_eq!(bands[2].unwrap().layer, gp::WM_LAYER_SYSTEM);
        assert!(bands[3].is_none());
        assert_eq!(warn, [false, false, false, true]);
    }

    #[test]
    fn plan_bands_fallback_activation_and_retirement() {
        // 底常量 fallback：空快照 = fallback-only（第 4 槽恰为
        // (0, fb_h−band_bot, fb_w, band_bot)）；零重叠（含半开邻接）激活、
        // 一像素重叠退役；退化 band_bot（0 / ≥fb_h）不建。
        let empty: [gp::WmEntry; 0] = [];
        let (bands, warn, n) = plan_bands(&empty, 0, 1080, 1920, 135);
        assert_eq!(n, 1);
        assert_eq!(warn, [false; BAND_SLOTS]);
        let fb = bands[3].unwrap();
        assert!(fb.fallback);
        assert_eq!(fb.layer, gp::WM_LAYER_SYSTEM);
        assert_eq!(fb.rect, gp::Rect { x: 0, y: 1920 - 135, w: 1080, h: 135 });
        // 顶带窗与底带零重叠 → fallback 仍占第 4 槽。
        let entries = [wm_ent(1, gp::WM_LAYER_SYSTEM, gp::WM_WIN_F_VISIBLE, 0, 0, 1080, 117)];
        let (bands, _, n) = plan_bands(&entries, 1, 1080, 1920, 135);
        assert_eq!(n, 2);
        assert!(bands[3].is_some());
        // 半开邻接（窗 y 1670..1785 vs 底带 1785..1920）零重叠 → 激活。
        let entries = [wm_ent(2, gp::WM_LAYER_SYSTEM, gp::WM_WIN_F_VISIBLE, 0, 1670, 1080, 115)];
        let (bands, _, _) = plan_bands(&entries, 1, 1080, 1920, 135);
        assert!(bands[3].is_some());
        // 一像素重叠（窗 y 1670..1786 vs 底带 1785..1920）→ 退役。
        let entries = [wm_ent(3, gp::WM_LAYER_SYSTEM, gp::WM_WIN_F_VISIBLE, 0, 1670, 1080, 116)];
        let (bands, _, _) = plan_bands(&entries, 1, 1080, 1920, 135);
        assert!(bands[3].is_none());
        // 退化 band_bot：0 与 ≥fb_h 都不建。
        let (b0, _, n0) = plan_bands(&empty, 0, 800, 600, 0);
        assert_eq!(n0, 0);
        assert!(b0[3].is_none());
        let (bh, _, _) = plan_bands(&empty, 0, 800, 600, 600);
        assert!(bh[3].is_none());
    }

    #[test]
    fn plan_bands_clips_window_rect_into_fb() {
        // 部分越界窗：rect∩fb 非空仍入槽，槽内 rect = 裁回 fb 界的交域；
        // 形态帽按窗自身 w/h 执法（h=300 帽外——裁后 100 也不收）。
        let entries = [wm_ent(1, gp::WM_LAYER_SERVICE, gp::WM_WIN_F_VISIBLE, 700, 550, 50, 100)];
        let (bands, warn, n) = plan_bands(&entries, 1, 800, 600, 44);
        assert_eq!(warn, [false; BAND_SLOTS]);
        assert_eq!(n, 1);
        assert_eq!(bands[0].unwrap().rect, gp::Rect { x: 700, y: 550, w: 50, h: 50 });
        assert!(bands[3].is_none()); // 裁后仍触底带区 → fallback 退役
        // 窗自身高超帽（裁后 h=100 在帽内）：拒 + warn[0]，仅 fallback 存活。
        let entries = [wm_ent(2, gp::WM_LAYER_SERVICE, gp::WM_WIN_F_VISIBLE, 0, 500, 800, 300)];
        let (bands, warn, n) = plan_bands(&entries, 1, 800, 600, 44);
        assert_eq!(n, 1); // fallback-only
        assert!(bands[0].is_none());
        assert!(bands[3].unwrap().fallback);
        assert_eq!(warn, [true, false, false, false]);
    }

    #[test]
    fn band_replay_plan_orders_service_before_system() {
        // 定序「序即正确性」（frame_flush_batch 先例）：SERVICE 槽先于
        // SYSTEM 槽，fallback 槽随 SYSTEM 组殿后——后画压先画。
        let bands = [
            Some(BandPlan { layer: gp::WM_LAYER_SYSTEM, rect: gp::Rect { x: 0, y: 0, w: 800, h: 40 }, fallback: false }),
            Some(BandPlan { layer: gp::WM_LAYER_SERVICE, rect: gp::Rect { x: 0, y: 40, w: 800, h: 40 }, fallback: false }),
            None,
            Some(BandPlan { layer: gp::WM_LAYER_SYSTEM, rect: gp::Rect { x: 0, y: 556, w: 800, h: 44 }, fallback: true }),
        ];
        let damage = [gp::Rect { x: 0, y: 0, w: 800, h: 600 }];
        let mut out = [(0usize, gp::Rect { x: 0, y: 0, w: 0, h: 0 }); BAND_SLOTS * gp::DAMAGE_MAX + 2];
        let n = band_replay_plan(&damage, 1, false, 800, 600, &bands, &mut out);
        assert_eq!(n, 3);
        assert_eq!(out[0].0, 1); // SERVICE 槽 1 先
        assert_eq!(out[1].0, 0); // SYSTEM 窗口带槽 0 次
        assert_eq!(out[2].0, 3); // fallback 槽 3 随 SYSTEM 序殿后
        assert_eq!(out[0].1, gp::Rect { x: 0, y: 40, w: 800, h: 40 });
        assert_eq!(out[2].1, gp::Rect { x: 0, y: 556, w: 800, h: 44 });
    }

    #[test]
    fn band_replay_plan_full_frame_always_triggers() {
        // FULL 帧恒触发（damage 视为单全屏 rect——无视 damage_n=0）：每 Some
        // 带恰出 1 条整带 rect；零带 plan（带面禁用形）= 0 条；非 FULL 与带
        // 零交 = 0 条。
        let bands = [
            Some(BandPlan { layer: gp::WM_LAYER_SYSTEM, rect: gp::Rect { x: 0, y: 0, w: 800, h: 40 }, fallback: false }),
            None,
            None,
            Some(BandPlan { layer: gp::WM_LAYER_SYSTEM, rect: gp::Rect { x: 0, y: 556, w: 800, h: 44 }, fallback: true }),
        ];
        let mut out = [(0usize, gp::Rect { x: 0, y: 0, w: 0, h: 0 }); BAND_SLOTS * gp::DAMAGE_MAX + 2];
        let no: [gp::Rect; 0] = [];
        let n = band_replay_plan(&no, 0, true, 800, 600, &bands, &mut out);
        assert_eq!(n, 2);
        assert_eq!(out[0], (0, gp::Rect { x: 0, y: 0, w: 800, h: 40 }));
        assert_eq!(out[1], (3, gp::Rect { x: 0, y: 556, w: 800, h: 44 }));
        let empty_bands = [None; BAND_SLOTS];
        assert_eq!(band_replay_plan(&no, 0, true, 800, 600, &empty_bands, &mut out), 0);
        let mid = [gp::Rect { x: 0, y: 300, w: 800, h: 100 }];
        assert_eq!(band_replay_plan(&mid, 1, false, 800, 600, &bands, &mut out), 0);
    }

    #[test]
    fn band_replay_plan_intersection_shapes() {
        // damage∩带求交形态（v2_rects_clip_into_shapes 先例）：部分重叠取交
        // 域、带序内 damage 保序、u32 溢出域（w=u32::MAX）不炸且裁回界内、
        // damage_n 之外的条目不参与。
        let bands = [
            Some(BandPlan { layer: gp::WM_LAYER_SERVICE, rect: gp::Rect { x: 100, y: 0, w: 600, h: 40 }, fallback: false }),
            None,
            None,
            None,
        ];
        let damage = [
            gp::Rect { x: 0, y: 0, w: 300, h: 20 },          // 左交：x 100..300
            gp::Rect { x: 600, y: 10, w: u32::MAX, h: 40 },  // 溢出域：交 x 600..700
            gp::Rect { x: 0, y: 500, w: 800, h: 50 },        // 零交
        ];
        let mut out = [(0usize, gp::Rect { x: 0, y: 0, w: 0, h: 0 }); BAND_SLOTS * gp::DAMAGE_MAX + 2];
        let n = band_replay_plan(&damage, 2, false, 800, 600, &bands, &mut out);
        assert_eq!(n, 2); // damage_n=2：第 3 条不参与
        assert_eq!(out[0], (0, gp::Rect { x: 100, y: 0, w: 200, h: 20 }));
        assert_eq!(out[1], (0, gp::Rect { x: 600, y: 10, w: 100, h: 30 }));
        // damage_n=3：第 3 条与带零交 → 仍 2 条。
        assert_eq!(band_replay_plan(&damage, 3, false, 800, 600, &bands, &mut out), 2);
    }

    #[test]
    fn replay_rows_u32_sentinel() {
        // 哨兵缓冲（berry-gfx icon_format.rs 形态蓝本）：A=0 透明键底穿透
        // （保底值不触——RGB 非零也跳，键在 A 位）、A!=0 一律覆写原值（半透
        // 也是不透明覆盖——1-bit 键非 blend）、返回写数 = 非 A=0 像素数。
        let mut dst = [0xDEAD_BEEFu32; 8];
        let src = [
            0x0000_0000, // A=0：跳
            0x00FF_0000, // A=0（RGB 非零也跳）
            0x8000_FF00, // 半透：原值覆写
            0xFFFF_FFFF, // 不透明
            0x0100_0000, // A 最小非零值：覆写
            0x0000_00FF, // A=0：跳
            0xFF00_00FF,
            0xAB12_3456,
        ];
        let n = replay_rows_u32(&mut dst, &src);
        assert_eq!(n, 5);
        assert_eq!(dst[0], 0xDEAD_BEEF); // 底穿透
        assert_eq!(dst[1], 0xDEAD_BEEF);
        assert_eq!(dst[2], 0x8000_FF00);
        assert_eq!(dst[3], 0xFFFF_FFFF);
        assert_eq!(dst[4], 0x0100_0000);
        assert_eq!(dst[5], 0xDEAD_BEEF);
        assert_eq!(dst[6], 0xFF00_00FF);
        assert_eq!(dst[7], 0xAB12_3456);
        // 全透行：0 写、底全穿透。
        let all_t = [0x00FF_FFFFu32; 4];
        let mut d4 = [7u32; 4];
        assert_eq!(replay_rows_u32(&mut d4, &all_t), 0);
        assert_eq!(d4, [7, 7, 7, 7]);
        // 长度不等按短者（防御档不 panic）。
        let mut d2 = [0u32; 2];
        assert_eq!(replay_rows_u32(&mut d2, &[0xFF00_0000; 3]), 2);
        assert_eq!(d2, [0xFF00_0000; 2]);
    }

    #[test]
    fn band_cache_bytes_gate() {
        // 容量边界（SPEC-batchB §5 矩阵 5）：ramfb 800 与 big 1080 两档行帽仍是 160、字节数不变；
        // 1638 宽随门收缩到 150 行（3,931,200 ≤ 门 3,932,160）——门 = 4 MiB 堆 − 256 KiB 保留额，改前
        // 1638 宽 160 行 4,193,280 B 在 fbinfo 页分走之后根本分不出来、整档禁用；fb_w=0（几何未就绪）拒。
        assert_eq!(band_cache_bytes(800), Some(800 * 225 * 4 * 4));
        assert_eq!(band_cache_bytes(1080), Some(1080 * 225 * 4 * 4));
        // 竖屏 1088 宽（2026-12-05 行帽抬到 225）：225 行 × 1088 × 16 = 3,916,800 B，在门 3,932,160 之内；
        // 1536 宽 160 行仍成立（1536×160×16 = 3,932,160 恰等于门——行帽由门定的最宽一档往上不受行帽常量影响）。
        assert_eq!(band_cache_bytes(1088), Some(1088 * 225 * 4 * 4));
        assert!(band_cache_bytes(1088).unwrap() <= BAND_CACHE_BYTES_MAX);
        assert_eq!(band_cache_bytes(1536), Some(1536 * 160 * 4 * 4));
        assert_eq!(band_cache_bytes(1638), Some(3_931_200));
        assert_eq!(band_cache_bytes(0), None);
        assert_eq!(BAND_SLOTS, 4);
        assert_eq!(BAND_H_CAP, 225);
        assert_eq!(BAND_CACHE_HEAP, 4 << 20);
        assert_eq!(BAND_CACHE_BYTES_MAX, BAND_CACHE_HEAP - BAND_CACHE_RESERVE);
        assert_eq!(BAND_CACHE_BYTES_MAX, 3_932_160);
    }

    #[test]
    fn band_cache_rows_tiers() {
        // 按帧宽分档（第二轮后半 PR-3）：窄幅 225 行（2026-12-05 起；1092 是行帽常量成立的最宽一档，
        // 1093 起随门收缩）；1537 起行帽随宽收缩且总字节恒 ≤ 门；1920 宽 128 行
        // （≥ big 档状态栏窗 117、≥ 紧凑档带窗 44——1920×1080 是紧凑档）、总量在门内——不再被整个禁用；
        // 行帽不足 BAND_ROWS_MIN 即禁用。
        for w in [800u32, 1080, 1088, 1091] {
            assert_eq!(band_cache_rows(w), 225, "w={w}");
        }
        assert_eq!(band_cache_rows(1092), 225);
        assert_eq!(band_cache_rows(1093), 224);
        assert_eq!(band_cache_rows(1536), 160);
        assert_eq!(band_cache_rows(1537), 159);
        assert_eq!(band_cache_rows(1638), 150);
        assert_eq!(band_cache_bytes(1638), Some(1638 * 150 * 4 * 4));
        assert_eq!(band_cache_rows(1920), 128);
        assert_eq!(band_cache_bytes(1920), Some(1920 * 128 * 4 * 4));
        assert!(band_cache_bytes(1920).unwrap() <= BAND_CACHE_BYTES_MAX);
        // 行帽恰为下限的最宽幅：2100（门 / (2100×16) = 117.03）；2101 起不足即禁用。
        assert_eq!(band_cache_rows(1941), 126);
        assert_eq!(band_cache_bytes(1941), Some(1941 * 126 * 4 * 4));
        assert_eq!(band_cache_rows(2100), 117);
        assert_eq!(band_cache_bytes(2100), Some(2100 * 117 * 4 * 4));
        assert_eq!(band_cache_rows(2101), 116);
        assert_eq!(band_cache_bytes(2101), None);
        assert_eq!(band_cache_rows(3840), 64);
        assert_eq!(band_cache_bytes(3840), None);
        assert_eq!(band_cache_rows(0), 0);
        // 任何宽度：要么禁用，要么总字节 ≤ 门（带缓存是静态堆里的一次性分配，越门即分配失败）。
        for w in 1..=4096u32 {
            if let Some(b) = band_cache_bytes(w) {
                assert!(b <= BAND_CACHE_BYTES_MAX, "w={w} b={b}");
                assert_eq!(b, w as usize * band_cache_rows(w) * 4 * BAND_SLOTS);
            }
        }
        // 现网带窗高度都在 1920 宽的行帽内：big 档状态栏窗 117、紧凑档带窗 44。
        assert!(band_cache_rows(1920) >= 117 && band_cache_rows(1920) >= 44);
        assert_eq!(BAND_ROWS_MIN, 117);
    }

    #[test]
    fn band_cache_enabled_implies_boot_face_fits() {
        // 钉 2026-12-01 的缺陷：门等于整堆，1920 宽带缓存 4,177,920 B 分完堆里只剩 12,240 B，
        // verbose 文字面第一笔（行环 512×192 B）就要 98,304 B → `boot face declined why=logface`。
        // 凡带缓存启用的宽度，fbinfo 页与带缓存落堆之后，文字面三项（行环、Face 本体、op=8 跟随
        // 缓冲）必须还装得下。常量取 berry-bootlog 公开面与本模块 `KLOG_BUF_DATA`
        // （128 KiB——16 环满载的稳妥截档；内核按 len 逐 CPU 写到装不下为止）。
        use berry_bootlog::{Face, DEFAULT_CAP, FOLLOW_V2_HDR_BYTES, LINE_BYTES};
        use core::mem::size_of;
        const HDR: usize = 16;
        const fn cost(n: usize) -> usize {
            HDR + ((n + 15) & !15)
        }
        const FBINFO_PAGE: usize = 4096;
        let text_face = cost(DEFAULT_CAP * LINE_BYTES) + cost(size_of::<Face>())
            + cost(FOLLOW_V2_HDR_BYTES + crate::bootlog::KLOG_BUF_DATA);
        let heap_free0 = BAND_CACHE_HEAP - HDR;
        // 量具自证——按缺陷形（门 = 整堆）用同一套模型算 1920 宽：带缓存 4,177,920、剩 12,240 < 文字面；本形剩 258,000。
        // 12,240 是模型算出来的（证的是「模型复现得了缺陷形」）；真靴上的余量打在串口
        // `guifbd: boot face declined why=logface free=` 行上，2026-12-01 的对照靴读到的就是 12240。
        let old_band = 1920 * 136 * 4 * BAND_SLOTS;
        assert_eq!(heap_free0 - cost(FBINFO_PAGE) - cost(old_band), 12_240);
        assert!(heap_free0 - cost(FBINFO_PAGE) - cost(old_band) < text_face);
        let band_1920 = band_cache_bytes(1920).expect("1920 宽带缓存必须启用（否则导航带无重放、BANDC/BANDR 自证不出）");
        let free_1920 = heap_free0 - cost(FBINFO_PAGE) - cost(band_1920);
        assert!(free_1920 >= text_face, "1920: free_after={free_1920} text_face={text_face}");
        // 改前第二个症状（门算出的带缓存在页之后分不出来、整档禁用）的 1638 宽也要在启用集里。
        assert_eq!(band_cache_bytes(1638), Some(1638 * 150 * 4 * BAND_SLOTS));
        let mut enabled = 0usize;
        for w in 1..=4096u32 {
            let Some(b) = band_cache_bytes(w) else { continue };
            enabled += 1;
            let free_after = heap_free0 - cost(FBINFO_PAGE) - cost(b);
            assert!(free_after >= text_face, "w={w} band={b} free_after={free_after} text_face={text_face}");
            // 带缓存加保留额不超堆：保留额是堆里真实存在的余量，不是账面数字。
            assert!(b + BAND_CACHE_RESERVE <= BAND_CACHE_HEAP, "w={w} band={b}");
        }
        assert!(enabled > 0);
    }

    #[test]
    fn band_cache_reserve_covers_components() {
        // 保留额逐项对账（含分配器块头与对齐）：fbinfo 页 + verbose 文字面三项 + splash 面两项 +
        // 零碎 2 KiB，之和不得超 BAND_CACHE_RESERVE（两个互斥的面都算进去——上估）。
        use berry_bootlog::{Face, DEFAULT_CAP, FOLLOW_V2_HDR_BYTES, LINE_BYTES};
        use berry_sys::BOOT_EV_CAP;
        use core::mem::size_of;
        const HDR: usize = 16;
        const fn cost(n: usize) -> usize {
            HDR + ((n + 15) & !15)
        }
        const ODDS_BYTES: usize = 2 * 1024;
        let page = cost(4096);
        let text_face = cost(DEFAULT_CAP * LINE_BYTES) + cost(size_of::<Face>())
            + cost(FOLLOW_V2_HDR_BYTES + crate::bootlog::KLOG_BUF_DATA);
        let splash = cost(size_of::<crate::bootface::Table>()) + cost(BOOT_EV_CAP);
        let sum = page + text_face + splash + ODDS_BYTES;
        assert!(
            BAND_CACHE_RESERVE >= sum,
            "reserve={BAND_CACHE_RESERVE} sum={sum} page={page} text_face={text_face} splash={splash}"
        );
        // 门 = 堆 − 保留额，三件常量互钉（宿主拿不到 berry-libc，堆容量在这里只钉数值；guest.rs 另有钉板）。
        assert_eq!(BAND_CACHE_HEAP, 4 << 20);
        assert_eq!(BAND_CACHE_RESERVE, 256 << 10);
        assert_eq!(BAND_CACHE_BYTES_MAX, BAND_CACHE_HEAP - BAND_CACHE_RESERVE);
        assert_eq!(BAND_CACHE_BYTES_MAX, 3_932_160);
    }

    #[test]
    fn await_verdict_truth_table() {
        use AwaitVerdict::*;
        // 表滞后且帽未到：一律续等（wid 在不在表都不看）。
        for in_table in [false, true] {
            assert_eq!(await_verdict(true, false, in_table), Hold, "in_table={in_table}");
        }
        // 表新鲜：wid 在表按表呈现、不在表当场 Hidden。
        assert_eq!(await_verdict(false, false, true), TakeTable);
        assert_eq!(await_verdict(false, false, false), GoneFresh);
        // 帽到：手里的表就是能拿到的最新表——在表按它呈现（loud），不在表 Hidden。
        for lagging in [false, true] {
            assert_eq!(await_verdict(lagging, true, true), TakeCap, "lagging={lagging}");
            assert_eq!(await_verdict(lagging, true, false), GoneCap, "lagging={lagging}");
        }
    }

    #[test]
    fn table_lagging_three_conditions() {
        // 三个「表可能滞后」条件任一成立即滞后；三者皆无才新鲜。
        for d in [false, true] {
            for i in [false, true] {
                for g in [false, true] {
                    assert_eq!(table_lagging(d, i, g), d || i || g, "d={d} i={i} g={g}");
                }
            }
        }
    }

    #[test]
    fn class_reads_table_only_occluder_classes() {
        // 看表的四档受门约束；Hidden 空集、InternalRefresh（P5 COMMIT 面）与 Unknown（走暂缓查表，另一条路）不看。
        assert!(class_reads_table(SurfaceClass::SysFace));
        assert!(class_reads_table(SurfaceClass::WinBand));
        assert!(class_reads_table(SurfaceClass::WinApp));
        assert!(class_reads_table(SurfaceClass::AppCompat));
        assert!(!class_reads_table(SurfaceClass::Hidden));
        assert!(!class_reads_table(SurfaceClass::InternalRefresh));
        assert!(!class_reads_table(SurfaceClass::Unknown));
    }

    // —— 带区两层合成纯面测试（系统栏与安全区规范 v1.0 第四节）——

    const E2E: u8 = gp::WM_WIN_F_EDGE_TO_EDGE;
    const S_DARK: u8 = gp::WM_WIN_F_STATUS_DARK_INK;
    const N_DARK: u8 = gp::WM_WIN_F_NAV_DARK_INK;

    #[test]
    fn classify_surface_sys_ink_and_reads_table() {
        // 0xFFFE 判在 wid 查表之前：即使表里有 id==0xFFFE 的窗也不冒领；空表仍认 SysInk。
        let entries = [
            wm_ent(0xFFFE, gp::WM_LAYER_APP, VIS | FOC, 0, 0, 800, 600),
            wm_ent(11, gp::WM_LAYER_APP, VIS, 0, 0, 800, 600),
        ];
        assert_eq!(INK_SURFACE_ID, 0xFFFE);
        assert_eq!(classify_surface(INK_SURFACE_ID, &entries, 2), SurfaceClass::SysInk);
        assert_eq!(classify_surface(INK_SURFACE_ID, &entries, 0), SurfaceClass::SysInk);
        assert!(class_reads_table(SurfaceClass::SysInk));
        // 与既有七变体互异。
        for other in [
            SurfaceClass::SysFace,
            SurfaceClass::InternalRefresh,
            SurfaceClass::AppCompat,
            SurfaceClass::WinBand,
            SurfaceClass::WinApp,
            SurfaceClass::Hidden,
            SurfaceClass::Unknown,
        ] {
            assert_ne!(SurfaceClass::SysInk, other);
        }
        // plan_targets 防御面：SysInk 不经普通 blit 路（误入即空集）。
        let mut sc = ClipScratch::new();
        let mut out = [rc(0, 0, 0, 0); CLIP_OUT_MAX];
        let p = plan_targets(
            SurfaceClass::SysInk,
            INK_SURFACE_ID,
            &[FULL_800],
            &entries,
            2,
            800,
            600,
            44,
            44,
            &[STATUS_800, NAV_800],
            &mut sc,
            &mut out,
        );
        assert_eq!((p.class, p.final_n), (SurfaceClass::SysInk, 0));
    }

    #[test]
    fn occluders_and_plan_targets_edge_to_edge() {
        let mut out = [rc(0, 0, 0, 0); gp::WM_WINDOWS_MAX + 1];
        let mut sc = ClipScratch::new();
        let mut pout = [rc(0, 0, 0, 0); CLIP_OUT_MAX];
        let nav = Some(NAV_800);
        let bands = [STATUS_800, NAV_800];

        // 现网带导航带窗的表：状态栏（SYSTEM|DESK）、桌面（APP|DESK）、导航带（SYSTEM|DESK）、
        // 铺到边整屏应用（APP|VIS|FOC|E2E）。
        let mut t = [wm_entry_zero(); 5];
        t[0] = wm_ent(2, gp::WM_LAYER_SYSTEM, VIS | DESK, 0, 0, 800, 117);
        t[1] = wm_ent(3, gp::WM_LAYER_APP, VIS | DESK, 0, 117, 800, 439);
        t[2] = wm_ent(5, gp::WM_LAYER_SYSTEM, VIS | DESK, 0, 556, 800, 44);
        t[3] = wm_ent(4, gp::WM_LAYER_APP, VIS | FOC | E2E, 0, 0, 800, 600);

        // 1) 铺到边主体：跳过启动器系统栏窗（状态栏、导航带）且不追加 nav_band → 零遮挡，整屏落 fb。
        let n = occluders_above(&t, 4, OcclSubject::Win(3), 800, 600, nav, &mut out);
        assert_eq!(n, 0);
        let p = plan_targets(SurfaceClass::WinApp, 4, &[FULL_800], &t, 4, 800, 600, 44, 44, &bands, &mut sc, &mut pout);
        assert_eq!((p.class, p.own, p.occ_n, p.final_n, p.overflow), (SurfaceClass::WinApp, Some(3), 0, 1, false));
        assert_eq!(pout[0], FULL_800);

        // 2) 加一枚 SERVICE 软键盘（底部 200px）：SERVICE 窗照旧挡铺到边应用。
        t[4] = wm_ent(9, gp::WM_LAYER_SERVICE, VIS, 0, 400, 800, 200);
        let n = occluders_above(&t, 5, OcclSubject::Win(3), 800, 600, nav, &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0], rc(0, 400, 800, 200));
        let p = plan_targets(SurfaceClass::WinApp, 4, &[FULL_800], &t, 5, 800, 600, 44, 44, &bands, &mut sc, &mut pout);
        assert_eq!((p.final_n, p.occ_n), (1, 1));
        assert_eq!(pout[0], rc(0, 0, 800, 400));

        // 3) 非桌面旗标的 SYSTEM 窗与叠序在上的 APP 窗照旧挡铺到边应用。
        let mut t_above = t;
        t_above[4] = wm_ent(10, gp::WM_LAYER_SYSTEM, VIS, 100, 100, 200, 80); // 无 DESK 旗标
        let n = occluders_above(&t_above, 5, OcclSubject::Win(3), 800, 600, nav, &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0], rc(100, 100, 200, 80));
        t_above[4] = wm_ent(11, gp::WM_LAYER_APP, VIS | FOC, 50, 200, 300, 150);
        t_above[4].z = 1; // 同层更高 z
        let n = occluders_above(&t_above, 5, OcclSubject::Win(3), 800, 600, nav, &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0], rc(50, 200, 300, 150));

        // 4) 对照：同一张表拿掉 E2E 旗 → 恢复旧遮挡集（状态栏 + 导航带窗 + nav_band），裁到内容带。
        let mut t_old = t;
        t_old[3].flags &= !E2E;
        let n = occluders_above(&t_old, 4, OcclSubject::Win(3), 800, 600, nav, &mut out);
        assert_eq!(n, 3);
        assert_eq!(out[0], STATUS_800);
        assert_eq!(out[1], NAV_800);
        assert_eq!(out[2], NAV_800);
        let p = plan_targets(SurfaceClass::WinApp, 4, &[FULL_800], &t_old, 4, 800, 600, 44, 44, &bands, &mut sc, &mut pout);
        assert_eq!((p.final_n, p.occ_n), (1, 3));
        assert_eq!(pout[0], rc(0, 117, 800, 439));

        // 5) SysFace 臂：前台是铺到边整屏应用时，不减带集、用整窗矩形 → 启动器旧带内帧整条不落。
        let p = plan_targets(SurfaceClass::SysFace, SYS_SURFACE_ID, &[FULL_800], &t, 4, 800, 600, 44, 44, &bands, &mut sc, &mut pout);
        assert_eq!((p.final_n, p.occ_n, p.occ0), (0, 1, FULL_800));
        // 对照：同一张表拿掉 E2E 旗 → 旧 APP 窗仍减带集，启动器照常写出状态栏与导航带两片。
        let p = plan_targets(SurfaceClass::SysFace, SYS_SURFACE_ID, &[FULL_800], &t_old, 4, 800, 600, 44, 44, &bands, &mut sc, &mut pout);
        assert_eq!((p.final_n, p.occ_n, p.occ0), (2, 1, rc(0, 117, 800, 439)));
        assert_eq!(pout[0], STATUS_800);
        assert_eq!(pout[1], NAV_800);
    }

    #[test]
    fn plan_band_carve_shapes() {
        let mk_band = |layer: u8, y: u32, w: u32, h: u32, fallback: bool| {
            Some(BandPlan { layer, rect: rc(0, y, w, h), fallback })
        };

        // 1) 1088 宽 band_rows=160：状态栏 117 + 导航带 135（两槽在用，可划 320 行、需 315 行）→ 全划得下。
        let b_big = [
            mk_band(gp::WM_LAYER_SYSTEM, 0, 1088, 117, false),
            mk_band(gp::WM_LAYER_SYSTEM, 1785, 1088, 135, false),
            None,
            None,
        ];
        let c_big = plan_band_carve(&b_big, 160, 1088);
        let c0 = c_big[0].expect("slot 0 carved");
        let c1 = c_big[1].expect("slot 1 carved");
        assert!(c_big[2].is_none() && c_big[3].is_none());
        assert!(c0.two_layer && c1.two_layer);
        assert_eq!(c0.rows, 117);
        assert_eq!(c1.rows, 135);
        assert_eq!(c0.under_off, 2 * 160 * 1088);
        assert_eq!(c0.mask_off, (c0.under_off + 117 * 1088) * 4);
        assert_eq!(c1.under_off, c0.under_off + 117 * 1088 + (117 * 1088 + 3) / 4);
        assert_eq!(c1.mask_off, (c1.under_off + 135 * 1088) * 4);
        // 不越块尾、不踩旧两槽、两槽 under/mask 互不重叠、全 u32 对齐。
        let total_u32 = BAND_SLOTS * 160 * 1088;
        let end_u32 = c1.under_off + 135 * 1088 + (135 * 1088 + 3) / 4;
        assert_eq!(end_u32 - c0.under_off, 315 * 1088);
        assert!(end_u32 <= total_u32);
        assert_eq!(c0.mask_off % 4, 0);
        assert_eq!(c1.mask_off % 4, 0);
        assert!(c0.mask_off + 117 * 1088 <= c1.under_off * 4);

        // 2) 800 宽紧凑档 44/44：宽裕划得下。
        let b_compact = [
            mk_band(gp::WM_LAYER_SYSTEM, 0, 800, 44, false),
            mk_band(gp::WM_LAYER_SYSTEM, 556, 800, 44, false),
            None,
            None,
        ];
        let c_compact = plan_band_carve(&b_compact, 160, 800);
        assert!(c_compact[0].unwrap().two_layer);
        assert!(c_compact[1].unwrap().two_layer);
        assert_eq!(c_compact[0].unwrap().rows, 44);
        assert_eq!(c_compact[1].unwrap().rows, 44);

        // 3) 三带（1088 宽 117/135/44）：used=3 只剩 160 行 → 槽 0（146.25 行）划得下，槽 1/2 划不下。
        let b_three = [
            mk_band(gp::WM_LAYER_SYSTEM, 0, 1088, 117, false),
            mk_band(gp::WM_LAYER_SYSTEM, 1785, 1088, 135, false),
            mk_band(gp::WM_LAYER_SYSTEM, 117, 1088, 44, false),
            None,
        ];
        let c_three = plan_band_carve(&b_three, 160, 1088);
        assert!(c_three[0].unwrap().two_layer);
        assert!(!c_three[1].unwrap().two_layer);
        assert!(!c_three[2].unwrap().two_layer);
        assert_eq!(c_three[1].unwrap().rows, 0);
        assert_eq!(c_three[2].unwrap().rows, 0);
        assert!(c_three[3].is_none());

        // SERVICE 层带恒 false 且不消耗可划区：槽 0(SYS 44) + 槽 1(SVC 44) + 槽 2(SYS 44) 剩 160 行，两 SYS 全划得下。
        let b_svc = [
            mk_band(gp::WM_LAYER_SYSTEM, 0, 800, 44, false),
            mk_band(gp::WM_LAYER_SERVICE, 44, 800, 44, false),
            mk_band(gp::WM_LAYER_SYSTEM, 556, 800, 44, false),
            None,
        ];
        let c_svc = plan_band_carve(&b_svc, 160, 800);
        assert!(c_svc[0].unwrap().two_layer);
        assert!(!c_svc[1].unwrap().two_layer);
        assert!(c_svc[2].unwrap().two_layer);

        // 4) 含 fallback 带：
        //    (a) 真实 plan_bands 布局（槽 0 状态栏 + 槽 3 fallback）：used=4 可划区为空 → 全 false，绝不踩槽 3 旧缓存。
        let b_fb3 = [
            mk_band(gp::WM_LAYER_SYSTEM, 0, 1088, 117, false),
            None,
            None,
            mk_band(gp::WM_LAYER_SYSTEM, 1785, 1088, 135, true),
        ];
        let c_fb3 = plan_band_carve(&b_fb3, 160, 1088);
        assert!(!c_fb3[0].unwrap().two_layer);
        assert!(c_fb3[1].is_none() && c_fb3[2].is_none());
        assert!(!c_fb3[3].unwrap().two_layer);
        //    (b) fallback 位本身不被排除（在非尾槽且有空闲区时照常划得下）。
        let b_fb1 = [
            mk_band(gp::WM_LAYER_SYSTEM, 0, 800, 44, false),
            mk_band(gp::WM_LAYER_SYSTEM, 556, 800, 44, true),
            None,
            None,
        ];
        let c_fb1 = plan_band_carve(&b_fb1, 160, 800);
        assert!(c_fb1[0].unwrap().two_layer);
        assert!(c_fb1[1].unwrap().two_layer);

        // 5) band_cache 禁用（band_rows == 0）、fb_w == 0、全空带、超行帽（1920 宽 band_rows=128）、非 4 倍宽对齐。
        let c_off = plan_band_carve(&b_big, 0, 1088);
        assert!(!c_off[0].unwrap().two_layer && c_off[0].unwrap().rows == 0);
        assert!(!c_off[1].unwrap().two_layer && c_off[1].unwrap().rows == 0);
        let c_w0 = plan_band_carve(&b_big, 160, 0);
        assert!(!c_w0[0].unwrap().two_layer);
        assert_eq!(plan_band_carve(&[None; BAND_SLOTS], 160, 1088), [None; BAND_SLOTS]);
        // 1920 宽 band_rows=128：117 状态栏在帽内划得下，135 导航带超帽 → false。
        let b_1920 = [
            mk_band(gp::WM_LAYER_SYSTEM, 0, 1920, 117, false),
            mk_band(gp::WM_LAYER_SYSTEM, 945, 1920, 135, false),
            None,
            None,
        ];
        let c_1920 = plan_band_carve(&b_1920, 128, 1920);
        assert!(c_1920[0].unwrap().two_layer);
        assert!(!c_1920[1].unwrap().two_layer);
        // 非 4 倍宽（fb_w=101）：mask 字节数 101 向上取整到 26 个 u32，下槽 under_off 保持对齐。
        let b_odd = [
            mk_band(gp::WM_LAYER_SYSTEM, 0, 101, 1, false),
            mk_band(gp::WM_LAYER_SYSTEM, 10, 101, 1, false),
            None,
            None,
        ];
        let c_odd = plan_band_carve(&b_odd, 160, 101);
        let o0 = c_odd[0].unwrap();
        let o1 = c_odd[1].unwrap();
        assert!(o0.two_layer && o1.two_layer);
        assert_eq!(o0.mask_off, (o0.under_off + 101) * 4);
        assert_eq!(o1.under_off, o0.under_off + 101 + 26);
        assert!(o0.mask_off + 101 <= o1.under_off * 4);
    }

    #[test]
    fn compose_row_u32_coverage_and_byte3() {
        // 墨色打包字节 3 恒 0（Rgbx 与 Bgrx 两档 × 深浅墨）。
        for fmt in [PixelFormat::Rgbx, PixelFormat::Bgrx] {
            for dark in [false, true] {
                let px = pack_ink_px(ink_rgb_for(dark), fmt);
                assert_eq!(px >> 24, 0, "ink byte 3 must be zero");
            }
        }
        assert_eq!(INK_LIGHT_RGB, [240, 240, 244]);
        assert_eq!(INK_DARK_RGB, [26, 26, 30]);

        // 三档覆盖率：0 还原底层、255 全墨、128 按公式混合；字节 3 全部保留 under 的值。
        let ink_px = pack_ink_px(INK_LIGHT_RGB, PixelFormat::Rgbx); // [244, 240, 240, 0] in LE
        let under = [
            u32::from_le_bytes([10, 20, 30, 0xAB]),
            u32::from_le_bytes([10, 20, 30, 0xCD]),
            u32::from_le_bytes([10, 20, 30, 0xFF]),
            u32::from_le_bytes([200, 100, 50, 0x00]),
        ];
        let mask = [0u8, 255, 128, 64];
        let mut dst = [0xDEAD_BEEFu32; 4];
        let n = compose_row_u32(&mut dst, &under, &mask, ink_px);
        assert_eq!(n, 4);
        // m == 0: 逐字节等于 under（覆盖掉 dst 原有的 0xDEAD_BEEF）。
        assert_eq!(dst[0], under[0]);
        // m == 255: 低三字节等于 ink_px，字节 3 取 under[1] 的 0xCD。
        let ib = ink_px.to_le_bytes();
        assert_eq!(dst[1].to_le_bytes(), [ib[0], ib[1], ib[2], 0xCD]);
        // m == 128 / 64: 低三字节逐个按 (ink*m + under*(255-m) + 127) / 255，字节 3 保留 under。
        for (idx, m) in [(2usize, 128u32), (3usize, 64u32)] {
            let ub = under[idx].to_le_bytes();
            let want = [
                ((ib[0] as u32 * m + ub[0] as u32 * (255 - m) + 127) / 255) as u8,
                ((ib[1] as u32 * m + ub[1] as u32 * (255 - m) + 127) / 255) as u8,
                ((ib[2] as u32 * m + ub[2] as u32 * (255 - m) + 127) / 255) as u8,
                ub[3],
            ];
            assert_eq!(dst[idx].to_le_bytes(), want, "idx={idx} m={m}");
        }
        // Bgrx 同公式字节位无关。
        let ink_bgr = pack_ink_px(INK_DARK_RGB, PixelFormat::Bgrx);
        let mut d1 = [0u32; 1];
        assert_eq!(compose_row_u32(&mut d1, &[u32::from_le_bytes([100, 150, 200, 0x55])], &[255], ink_bgr), 1);
        assert_eq!(d1[0].to_le_bytes(), [INK_DARK_RGB[0], INK_DARK_RGB[1], INK_DARK_RGB[2], 0x55]);
        // 长度不等按短者、空切片返 0。
        let mut short = [0u32; 2];
        assert_eq!(compose_row_u32(&mut short, &under, &mask, ink_px), 2);
        assert_eq!(compose_row_u32(&mut [], &under, &mask, ink_px), 0);
    }

    #[test]
    fn fg_edge_to_edge_ink_truth_table() {
        let sb = wm_ent(2, gp::WM_LAYER_SYSTEM, VIS | DESK, 0, 0, 800, 117);
        let desk = wm_ent(3, gp::WM_LAYER_APP, VIS | DESK | E2E | S_DARK, 0, 0, 800, 600);
        // 空表 / 只有系统栏与桌面（即使桌面带 E2E）→ None。
        assert_eq!(fg_edge_to_edge_ink(&[], 0), None);
        assert_eq!(fg_edge_to_edge_ink(&[sb, desk], 2), None);
        // 旧窗前台（不带 E2E）→ None。
        let old_app = wm_ent(4, gp::WM_LAYER_APP, VIS | FOC, 0, 117, 800, 439);
        assert_eq!(fg_edge_to_edge_ink(&[sb, desk, old_app], 3), None);
        // 铺到边窗前台：四组墨色位。
        for (flags_ink, expect_ink) in [
            (0u8, 0u8),
            (S_DARK, gp::WM_BAR_F_STATUS_DARK_INK),
            (N_DARK, gp::WM_BAR_F_NAV_DARK_INK),
            (S_DARK | N_DARK, gp::WM_BAR_F_STATUS_DARK_INK | gp::WM_BAR_F_NAV_DARK_INK),
        ] {
            let app = wm_ent(7, gp::WM_LAYER_APP, VIS | FOC | E2E | flags_ink, 0, 0, 800, 600);
            assert_eq!(fg_edge_to_edge_ink(&[sb, desk, app], 3), Some((7, expect_ink)));
        }
        // 隐藏 / 零面积铺到边窗不参选。
        let hidden = wm_ent(8, gp::WM_LAYER_APP, FOC | E2E | S_DARK, 0, 0, 800, 600);
        assert_eq!(fg_edge_to_edge_ink(&[sb, desk, hidden], 3), None);
        let zero = wm_ent(9, gp::WM_LAYER_APP, VIS | FOC | E2E | S_DARK, 0, 0, 0, 600);
        assert_eq!(fg_edge_to_edge_ink(&[sb, desk, zero], 3), None);
        // 持焦优先：旧窗持焦 + 非焦铺到边窗 → None；铺到边窗持焦 + 非焦旧窗 → Some。
        let e2e_nf = wm_ent(10, gp::WM_LAYER_APP, VIS | E2E | N_DARK, 0, 0, 800, 600);
        assert_eq!(fg_edge_to_edge_ink(&[sb, desk, e2e_nf, old_app], 4), None);
        let old_nf = wm_ent(11, gp::WM_LAYER_APP, VIS, 0, 117, 800, 439);
        let e2e_f = wm_ent(12, gp::WM_LAYER_APP, VIS | FOC | E2E | S_DARK, 0, 0, 800, 600);
        assert_eq!(fg_edge_to_edge_ink(&[sb, desk, old_nf, e2e_f], 4), Some((12, gp::WM_BAR_F_STATUS_DARK_INK)));
        // count 前缀截断。
        assert_eq!(fg_edge_to_edge_ink(&[sb, desk, old_nf, e2e_f], 3), None);
    }

    /// 2026-12-05 显示适配与设计令牌底座第 4 步：1088 宽的行帽 225 下，竖屏 1080P 的两条带从显示比例 80% 到
    /// 140% 的每一档（密度 2.4 到 4.2）都划得下两层合成；改前的 160 行帽在 105% 就划不下——行帽抬高的缘由。
    #[test]
    fn band_carve_holds_both_bands_across_the_display_scale_range() {
        let mk_band = |layer: u8, y: u32, w: u32, h: u32| Some(BandPlan { layer, rect: rc(0, y, w, h), fallback: false });
        for permille in [800u32, 850, 900, 950, 1000, 1050, 1100, 1200, 1300, 1400] {
            let spec = gp::display_spec_for(1080, 1920, None, permille);
            let (status, nav) = (spec.status_h(), spec.nav_h());
            let bands = [
                mk_band(gp::WM_LAYER_SYSTEM, 0, 1088, status),
                mk_band(gp::WM_LAYER_SYSTEM, 1920 - nav, 1088, nav),
                None,
                None,
            ];
            let c = plan_band_carve(&bands, band_cache_rows(1088), 1088);
            assert_eq!(band_cache_rows(1088), 225);
            assert!(c[0].unwrap().two_layer && c[1].unwrap().two_layer, "display scale {permille}: status {status}, nav {nav}");
            assert_eq!((c[0].unwrap().rows, c[1].unwrap().rows), (status as usize, nav as usize));
            // 改前的行帽 160：只有显示比例不超过 100% 的档两条带都划得下。
            let old = plan_band_carve(&bands, 160, 1088);
            let both = old[0].unwrap().two_layer && old[1].unwrap().two_layer;
            assert_eq!(both, permille <= 1000, "at the old cap: display scale {permille}");
        }
    }

    #[test]
    fn band_ink_bit_and_under_cov_helpers() {
        let mut sb = wm_ent(2, gp::WM_LAYER_SYSTEM, VIS | DESK, 0, 0, 800, 44);
        sb.group = gp::WM_SYS_ROLE_STATUS;
        let mut nav = wm_ent(5, gp::WM_LAYER_SYSTEM, VIS | DESK, 0, 556, 800, 44);
        nav.group = gp::WM_SYS_ROLE_NAV;
        let b_top = BandPlan { layer: gp::WM_LAYER_SYSTEM, rect: rc(0, 0, 800, 44), fallback: false };
        let b_bot = BandPlan { layer: gp::WM_LAYER_SYSTEM, rect: rc(0, 556, 800, 44), fallback: false };
        let b_fb = BandPlan { layer: gp::WM_LAYER_SYSTEM, rect: rc(0, 556, 800, 44), fallback: true };
        assert_eq!(band_ink_bit(&b_top, &[sb, nav], 2, 800, 600), gp::WM_BAR_F_STATUS_DARK_INK);
        assert_eq!(band_ink_bit(&b_bot, &[sb, nav], 2, 800, 600), gp::WM_BAR_F_NAV_DARK_INK);
        assert_eq!(band_ink_bit(&b_fb, &[], 0, 800, 600), gp::WM_BAR_F_NAV_DARK_INK);
        // 未填角色（NONE）按竖向中点回退。
        let sb0 = wm_ent(2, gp::WM_LAYER_SYSTEM, VIS | DESK, 0, 0, 800, 44);
        let nav0 = wm_ent(5, gp::WM_LAYER_SYSTEM, VIS | DESK, 0, 556, 800, 44);
        assert_eq!(band_ink_bit(&b_top, &[sb0, nav0], 2, 800, 600), gp::WM_BAR_F_STATUS_DARK_INK);
        assert_eq!(band_ink_bit(&b_bot, &[sb0, nav0], 2, 800, 600), gp::WM_BAR_F_NAV_DARK_INK);

        // 覆盖位图：0 行、64/128/160 边界、缺 1 行不通过、清除后不通过、越界不 panic。
        let mut cov = [0u64; UNDER_COV_WORDS];
        assert!(!under_cov_full(&cov, 0));
        assert!(!under_cov_full(&cov, 1));
        for r in 0..160 {
            under_cov_set(&mut cov, r);
        }
        assert!(under_cov_full(&cov, 64));
        assert!(under_cov_full(&cov, 128));
        assert!(under_cov_full(&cov, 160));
        assert!(!under_cov_full(&cov, 161));
        assert!(!under_cov_full(&cov, 193));
        under_cov_clear(&mut cov, 63);
        assert!(!under_cov_full(&cov, 64));
        assert!(!under_cov_full(&cov, 160));
        under_cov_set(&mut cov, 63);
        assert!(under_cov_full(&cov, 160));
        // 越界无操作不 panic。
        under_cov_set(&mut cov, 999);
        under_cov_clear(&mut cov, 999);
        assert!(under_cov_full(&cov, 160));
    }

    #[test]
    fn wm_metrics_helper_updates_only_capability_gated_events() {
        let c = gp::WmConfigureMetrics { window_id: 7, width_vp: 800, height_vp: 1280, safe_top: 1, safe_bottom: 2, safe_left: 3, safe_right: 4, safe_ime: 5, src_bits: 1 };
        let d = gp::WmDisplayMetrics { shell_kind: 2, density_q8: 512, input_caps: 3 };
        let mut st = WmMetricsState::EMPTY;
        assert_eq!(apply_wm_metrics(&mut st, &gp::WmEvt::Configure(c), false), WmMetricsApply::Unsupported);
        assert_eq!(st, WmMetricsState::EMPTY);
        assert_eq!(apply_wm_metrics(&mut st, &gp::WmEvt::Configure(c), true), WmMetricsApply::Updated);
        assert_eq!(st.configure, Some(c));
        assert_eq!(apply_wm_metrics(&mut st, &gp::WmEvt::DisplayMetrics(d), true), WmMetricsApply::Updated);
        assert_eq!(st.display, Some(d));
        assert_eq!(apply_wm_metrics(&mut st, &gp::WmEvt::Back(1), true), WmMetricsApply::Ignored);
    }

    #[test]
    fn point_in_any_handles_u32_edge_without_overflow() {
        let edge = [rc(u32::MAX - 5, u32::MAX - 5, 100, 100)];
        assert!(point_in_any(&edge, 1, u32::MAX, u32::MAX));
        assert!(point_in_any(&edge, 1, u32::MAX - 5, u32::MAX - 5));
        assert!(!point_in_any(&edge, 1, u32::MAX - 6, u32::MAX));
        assert!(!point_in_any(&edge, 1, u32::MAX, u32::MAX - 6));
    }

    #[test]
    fn plan_targets_clamps_nav_band_and_band_carve_guards_overflow() {
        // 小屏 fb_h=20 < band_bot=44：nav_band 夹到 [0, 20)，不下溢 panic，且全遮非铺到边应用窗。
        let app = wm_ent(7, gp::WM_LAYER_APP, VIS | FOC, 0, 0, 64, 20);
        let entries = [app];
        let mut sc = ClipScratch::new();
        let mut out = [rc(0, 0, 0, 0); 16];
        let plan = plan_targets(
            SurfaceClass::WinApp,
            7,
            &[rc(0, 0, 64, 20)],
            &entries,
            1,
            64,
            20,
            10,
            44,
            &[],
            &mut sc,
            &mut out,
        );
        assert_eq!(plan.final_n, 0, "clamped nav band covers full tiny fb");
        assert_eq!(plan.occ_n, 1);
        assert_eq!(plan.occ0, rc(0, 0, 64, 20));

        // plan_band_carve：stride*BAND_SLOTS 溢出 usize 时不可把 end 假定为 usize::MAX。
        let huge_w = usize::MAX / BAND_SLOTS + 1;
        let bands: [Option<BandPlan>; BAND_SLOTS] = [
            Some(BandPlan { layer: gp::WM_LAYER_SYSTEM, rect: rc(0, 0, 800, 1), fallback: false }),
            None,
            None,
            None,
        ];
        let carved = plan_band_carve(&bands, 1, huge_w);
        assert!(!carved[0].unwrap().two_layer, "overflowing total buffer must reject carving");
        // 第二形：总容量本身不溢出，但墨面字节偏移 (cur + need) × 4 溢出——同样整体拒绝。
        let w8 = usize::MAX / 8 + 1;
        let carved2 = plan_band_carve(&bands, 1, w8);
        assert!(!carved2[0].unwrap().two_layer, "byte-offset overflow must reject carving");
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct MetricsSeqState {
        window_id: u16,
        serial: u32,
        density_q8: u32,
        width_vp: u32,
        height_vp: u32,
    }

    fn apply_metrics_event(
        state: &mut MetricsSeqState,
        expected_window: u16,
        serial: u32,
        frame: &[u8],
    ) -> bool {
        let Some(evt) = gp::parse_wm_evt(frame) else { return false };
        match evt {
            gp::WmEvt::Configure(c) => {
                if c.window_id != expected_window || c.width_vp == 0 || c.height_vp == 0 || serial <= state.serial {
                    return false;
                }
                state.window_id = c.window_id;
                state.serial = serial;
                state.width_vp = c.width_vp;
                state.height_vp = c.height_vp;
                true
            }
            gp::WmEvt::DisplayMetrics(d) => {
                if d.density_q8 < 128 || d.density_q8 > 1536 || serial <= state.serial {
                    return false;
                }
                state.serial = serial;
                state.density_q8 = d.density_q8;
                true
            }
            _ => false,
        }
    }

    #[test]
    fn wm_metrics_sequence_accepts_latest_and_rejects_stale_or_wrong_window() {
        let mut state = MetricsSeqState { window_id: 7, serial: 0, density_q8: 256, width_vp: 800, height_vp: 1280 };
        let c = gp::WmConfigureMetrics { window_id: 7, width_vp: 600, height_vp: 800, safe_top: 0, safe_bottom: 0, safe_left: 0, safe_right: 0, safe_ime: 0, src_bits: 0 };
        let d = gp::WmDisplayMetrics { shell_kind: 3, density_q8: 512, input_caps: 0 };
        let mut buf = [0u8; 32];
        let n = gp::encode_wm_evt_configure(&mut buf, c).unwrap();
        assert!(apply_metrics_event(&mut state, 7, 1, &buf[..n]));
        let after = state;
        let m = gp::encode_wm_evt_display_metrics(&mut buf, d).unwrap();
        assert!(apply_metrics_event(&mut state, 7, 2, &buf[..m]));
        assert_eq!(state.density_q8, 512);
        assert!(!apply_metrics_event(&mut state, 7, 2, &buf[..m]));
        assert_eq!(state.serial, 2);
        assert!(!apply_metrics_event(&mut state, 7, 1, &buf[..m]));
        let wrong = gp::WmConfigureMetrics { window_id: 9, ..c };
        let k = gp::encode_wm_evt_configure(&mut buf, wrong).unwrap();
        assert!(!apply_metrics_event(&mut state, 7, 3, &buf[..k]));
        assert_eq!(state.serial, 2);
        assert_eq!(after.width_vp, 600);
    }

    #[test]
    fn wm_metrics_sequence_rejects_low_density_truncation_and_tail_without_state_change() {
        let mut state = MetricsSeqState { window_id: 7, serial: 4, density_q8: 256, width_vp: 800, height_vp: 1280 };
        let before = state;
        let bad = gp::WmDisplayMetrics { shell_kind: 3, density_q8: 127, input_caps: 0 };
        let mut buf = [0u8; 32];
        let n = gp::encode_wm_evt_display_metrics(&mut buf, bad).unwrap();
        assert!(!apply_metrics_event(&mut state, 7, 5, &buf[..n]));
        assert_eq!(state, before);
        let good = gp::WmConfigureMetrics { window_id: 7, width_vp: 840, height_vp: 1280, safe_top: 0, safe_bottom: 0, safe_left: 0, safe_right: 0, safe_ime: 0, src_bits: 0 };
        let n = gp::encode_wm_evt_configure(&mut buf, good).unwrap();
        assert!(!apply_metrics_event(&mut state, 7, 5, &buf[..n - 1]));
        assert_eq!(state, before);
        let mut tail = [0u8; 23];
        tail[..n].copy_from_slice(&buf[..n]);
        tail[n] = 0xaa;
        assert!(!apply_metrics_event(&mut state, 7, 5, &tail[..n + 1]));
        assert_eq!(state, before);
    }

    #[test]
    fn panelarb_receipt_cap_clamps_sources_across_generations() {
        let cfg = gp::softpanel::PanelCfg::DEFAULT;
        let mut arb = gp::arbiter::Arbiter::new(&cfg, 120);

        let down = arb
            .apply_tier_projection(1, 60, 60, 0)
            .expect("first receipt generation");
        assert_eq!(down.cap_hz, 60);
        assert_eq!(down.source_hz, 120);
        assert_eq!(down.decision, gp::arbiter::Decision::Switch {
            hz: 60,
            src: gp::arbiter::Src::TierCap,
        });
        assert_eq!(arb.hz(), 60, "pressure downshift is same-frame arbiter state");
        assert_eq!(arb.tier_cap_hz(), 60);

        // Duplicate and stale generations cannot reopen the cap.
        assert!(arb.apply_tier_projection(1, 120, 120, 1).is_none());
        assert!(arb.apply_tier_projection(0, 120, 120, 2).is_none());
        assert_eq!(arb.tier_cap_hz(), 60);

        // A high-rate vote and boost source remain capped while the pressure
        // receipt is active.
        assert_eq!(
            arb.on_vote(
                2,
                false,
                gp::arbiter::Ballot {
                    sticky: false,
                    intent: gp::Intent::Interactive as u8,
                    min_hz: 0,
                    max_hz: 240,
                    preferred_hz: 120,
                },
            ),
            gp::arbiter::Decision::Stay,
            "vote source cannot exceed the receipt cap"
        );
        assert_eq!(
            arb.on_input_pulse(3, false),
            gp::arbiter::Decision::Stay,
            "boost cannot exceed the receipt cap"
        );
        assert!(arb.hz() <= 60);
    }

    #[test]
    fn panelarb_release_returns_only_to_new_cap() {
        let cfg = gp::softpanel::PanelCfg::DEFAULT;
        let mut arb = gp::arbiter::Arbiter::new(&cfg, 120);
        let _ = arb.apply_tier_projection(1, 60, 60, 0);

        let release = arb
            .apply_tier_projection(2, 120, 120, 1)
            .expect("new pressure generation");
        assert_eq!(release.cap_hz, 120);
        assert_eq!(release.source_hz, 120);
        assert_eq!(release.decision, gp::arbiter::Decision::Switch {
            hz: 120,
            src: gp::arbiter::Src::TierCap,
        });
        assert_eq!(arb.hz(), 120);
        assert!(arb.hz() <= release.cap_hz);

        // A later lower cap wins even when the source remains a 120 Hz vote.
        let later = arb
            .apply_tier_projection(3, 60, 120, 2)
            .expect("later pressure generation");
        assert_eq!(later.cap_hz, 60);
        assert_eq!(arb.hz(), 60);
        assert!(arb.hz() <= later.cap_hz);
    }

    /// CPU×GPU 降档跨层：`berry-policy::for_gfx` 把 G4 回执的 240 Hz 交集到
    /// Raster2d 的 120 Hz，启动拍把投影两帽喂给仲裁器后 `tier_cap_hz` 与
    /// 高票源都压在 120；G1 回执（现行 virtio-gpu 2D 靴）保持 60 不变。
    #[test]
    fn panelarb_consumes_backend_intersected_ceiling() {
        let cfg = gp::softpanel::PanelCfg::DEFAULT;
        let receipt = berry_sys::TierReceipt {
            cpu_tier: 3,
            screen_tier: 4,
            gpu_tier: 4,
            effects_tier: 4,
            max_refresh_hz: 240,
            target_fps_cap: 240,
            ..berry_sys::TierReceipt::zeroed()
        };
        let (_, tier) = berry_policy::TierProjection::from_receipt(receipt)
            .for_gfx()
            .expect("display + raster backend");
        let mut arb = gp::arbiter::Arbiter::new(&cfg, 240);
        let update = arb
            .apply_tier_projection(tier.receipt.gen, tier.max_refresh_hz, tier.target_fps_cap, 0)
            .expect("boot generation applies");
        assert_eq!((update.cap_hz, update.source_hz), (120, 240));
        assert_eq!(arb.tier_cap_hz(), 120);
        assert_eq!(arb.hz(), 120);
        assert_eq!(
            arb.on_vote(
                1,
                false,
                gp::arbiter::Ballot {
                    sticky: false,
                    intent: gp::Intent::Interactive as u8,
                    min_hz: 0,
                    max_hz: 480,
                    preferred_hz: 240,
                },
            ),
            gp::arbiter::Decision::Stay,
            "vote source cannot exceed the raster-intersected ceiling"
        );
        assert!(arb.hz() <= 120);

        let raster = berry_sys::TierReceipt {
            gpu_tier: 1,
            effects_tier: 2,
            max_refresh_hz: 60,
            target_fps_cap: 60,
            ..receipt
        };
        let (_, tier) = berry_policy::TierProjection::from_receipt(raster).for_gfx().unwrap();
        assert_eq!((tier.max_refresh_hz, tier.target_fps_cap), (60, 60));
        let mut arb = gp::arbiter::Arbiter::new(&cfg, 60);
        let update = arb
            .apply_tier_projection(tier.receipt.gen, tier.max_refresh_hz, tier.target_fps_cap, 0)
            .expect("boot generation applies");
        assert_eq!(update.cap_hz, 60);
        assert_eq!(arb.tier_cap_hz(), 60);
    }

}
