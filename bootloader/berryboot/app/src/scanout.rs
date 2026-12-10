//! virtio-gpu 复起扫描输出（B10 第二件；单独成文件，失败路径全部是「跳过」）。
//!
//! 背景（契约 §2 第三棒）：固件在 EBS 回调里把可见面（virtio-gpu）的扫描输出拆
//! 掉，QEMU 随即显示 `Display output is not active.` 占位图。本模块在 **EBS 后、
//! MMU 与缓存都已关** 的位置自己驱动 virtio-gpu（modern 传输层，VERSION 2）：
//! `RESOURCE_CREATE_2D` → `RESOURCE_ATTACH_BACKING`（backing 就是第 0 帧缓冲）→
//! `TRANSFER_TO_HOST_2D`（整幅）→ `SET_SCANOUT`（scanout 0）→ `RESOURCE_FLUSH`，
//! 每条命令等它的应答。先传内容后切扫描源。固件那一刀装载器拦不住，所以
//! 占位图在「固件黑屏」与「第 0 帧」之间还有一段——本模块紧跟在 EBS 与关
//! MMU 之后跑，把这一段压到一次接链的长度（2026-11-30 迹点实测：宿主安静时
//! 3.5 毫秒，宿主载荷 19 时 5 到 37 毫秒，长出的部分在设备侧处理命令上）。
//!
//! **离开时设备是活的**：收尾序跑完不复位——状态位四位全置
//! （[`vio::ST_LIVE`]），扫描输出指着本模块建的 1 号资源，控制队列上恰好发布了
//! [`vio::LIVE_CTRL_PUBLISHED`] 条命令。guifbd 接管时读到这个状态就不复位，
//! 换环、序号续着往下发（`guifbd/src/guest.rs` 的续用序）；它若照规范复位，
//! 屏上会再闪一次占位图。两头靠 `berry-virtio` 的两个常量对上。
//!
//! 纪律：
//! - 只支持 VERSION 2；设备不在或是旧式传输层 → [`Outcome::Skip`]；任一步失败
//!   → [`Outcome::Fail`]。两条都是「占位图照旧」，不是死机。
//! - 门铃前描述符、命令都经非缓存写入直接落 DRAM（缓存已关——这是放在 EBS
//!   后的理由，不在 EFI 语境做缓存维护）；设备写回的 used 环与应答也直接从
//!   DRAM 读。
//! - 命令不用间接描述符：每条命令是 [命令 | 应答] 两段直链，backing 是
//!   `AllocatePages` 出品的连续物理段、单 entry。协商仍收 `VIRTIO_F_VERSION_1`
//!   并在设备给时收 `INDIRECT_DESC`：设备留给 guifbd 续用，特性一经
//!   FEATURES_OK 就改不了，而 guifbd 的帧命令走间接描述符。设备不给
//!   `INDIRECT_DESC` 时只收 `VERSION_1`，照常离开——guifbd 续用的第一条命令
//!   会发不出去，它自己退回复位初始化。
//! - 常量与编解码单源：寄存器偏移、环布局、`put_desc`/`publish` 来自
//!   `berry-virtio`；命令编码与应答分派来自 `berry-gpuproto`——本文件不复制
//!   任何线上格式。
//!
//! 设备口 [`Dev`]：真臂 [`MmioDev`] 是 volatile MMIO 读写、门铃只写
//! `Q_NOTIFY`；宿主测试的假设备在门铃里消费 avail 环、写 used 环与应答缓冲
//! （它拿到的就是设备看到的 DMA 内存），整条传输层可在宿主跑通并注入故障。

use berry_gpuproto as vgp;
use berry_virtio as vio;

/// QEMU virt 的 virtio-mmio 窗（32 槽 × 0x200）——与 `arch/aarch64` 的
/// `VIRTIO_MMIO0_PA`/`VIRTIO_MMIO_LEN` 同值。
pub const MMIO_BASE: usize = 0x0A00_0000;
/// 槽距。
pub const MMIO_STRIDE: usize = 0x200;
/// 槽数。
pub const MMIO_SLOTS: usize = 32;
/// 控制队列目标档（vblk/guifbd 同档；设备 `QueueNumMax` 更小就按设备的）。
pub const QSIZE: usize = 16;
/// 等应答的轮询帽（读 used.idx；hvf 下设备在门铃返回前就答完，帽只在设备
/// 坏时走到）。
pub const POLL_CAP: u32 = 1_000_000;
/// 复位等待的轮询帽。
pub const RESET_CAP: u32 = 1_000_000;
/// 应答头长（NODATA 与错误族同形）。
pub const RESP_SZ: usize = vgp::RESP_OK_NODATA_SZ;
/// 本模块用的资源号（复位后设备资源表已空）。设备活着交给 guifbd 时这个资源
/// 仍在扫描，guifbd 续用就另建 2 号；它走复位初始化时资源表已空，仍用 1 号。
pub const RES_ID: u32 = 1;
/// 扫描输出 0。
pub const SCANOUT_ID: u32 = 0;

/// 结果（自证行 `scanout=` 的取值）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// 五条命令全部即答 OK，扫描输出已指向第 0 帧缓冲。
    Ok,
    /// 没做：设备不在、旧式传输层、几何或地址不合（占位图照旧）。
    Skip,
    /// 做了但某一步失败（协商、建队、任一命令拒或超时）。
    Fail,
}

/// 失败现场（调试面：verbose 形自证行之后的 `scanout-dbg:` 行用；全零 = 没走到失败的命令）。
#[derive(Clone, Copy, Default, Debug)]
pub struct FailInfo {
    pub used: u16,
    pub status: u32,
    pub isr: u32,
    pub qready: u32,
    pub qnum: u32,
    pub rtype: u32,
    pub polls: u32,
}

/// 扫槽结果。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scan {
    /// 找到 modern 传输层的 GPU：寄存器基址。
    Found(usize),
/// 有 GPU 槽但传输层不是 VERSION 2（旧式）。
    Legacy,
    /// 没有 GPU。
    None,
}

/// 设备口：寄存器读写 + 门铃。
pub trait Dev {
    /// 读 32 位寄存器（`off` = 规范偏移，LE）。
    fn rd(&mut self, off: usize) -> u32;
    /// 写 32 位寄存器。
    fn wr(&mut self, off: usize, v: u32);
    /// 敲队列 `q` 的门铃。设备看到的 DMA 内存一并给出：`ring` 是整 virtqueue
    /// 页，`dma` 是命令/应答页（真设备忽略这两个切片，假设备在此时消费并写
    /// 回 used 环与应答）。
    fn notify(&mut self, q: u32, ring: &mut [u8], dma: &mut [u8]);
    /// 时基（滴答数；0 = 无时钟，等应答改按轮询帽）。真臂读 CNTVCT。
    fn ticks(&mut self) -> u64 {
        0
    }
}

/// 真臂：槽基址加偏移的 volatile 访问；门铃只写 `Q_NOTIFY`。
pub struct MmioDev {
    pub base: usize,
}

impl Dev for MmioDev {
    #[inline]
    fn rd(&mut self, off: usize) -> u32 {
        // SAFETY：virtio-mmio 寄存器对齐 32 位只读；MMU 关后 VA=PA。
        unsafe { ((self.base + off) as *const u32).read_volatile() }
    }
    #[inline]
    fn wr(&mut self, off: usize, v: u32) {
        // SAFETY：对齐 32 位写（Device 语义，不合并）。
        unsafe { ((self.base + off) as *mut u32).write_volatile(v) }
    }
    #[inline]
    fn notify(&mut self, q: u32, _ring: &mut [u8], _dma: &mut [u8]) {
        // 描述符与命令的内存写在门铃写之前可见（缓存已关，屏障是保险）。
        unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)) };
        self.wr(vio::mmio::Q_NOTIFY, q);
    }
    #[inline]
    fn ticks(&mut self) -> u64 {
        crate::cntvct()
    }
}

/// 扫 32 槽找 GPU（`rd(base, off)` 由调用方给——真臂 volatile，宿主向量）：
/// MagicValue 须是 `virt`（不是就跳过该槽——空槽读回 0 合法），DeviceID 16 是
/// GPU，Version 须是 2。首 GPU 槽即返。
pub fn scan(mut rd: impl FnMut(usize, usize) -> u32) -> Scan {
    for slot in 0..MMIO_SLOTS {
        let base = MMIO_BASE + slot * MMIO_STRIDE;
        if rd(base, vio::mmio::MAGIC) != vio::mmio::MAGIC_VAL {
            continue;
        }
        if rd(base, vio::mmio::DEVICE_ID) != vio::mmio::DEVICE_ID_GPU {
            continue;
        }
        return if rd(base, vio::mmio::VERSION) == vio::mmio::VERSION_MODERN {
            Scan::Found(base)
        } else {
            Scan::Legacy
        };
    }
    Scan::None
}

/// modern 协商（guifbd `vio_negotiate` 同形）：复位 → ACK|DRIVER → 设备特性两页
/// 读 → 必有 VERSION_1 → 驱动特性两页写（页 0：设备给就收 INDIRECT_DESC）→
/// FEATURES_OK 回读验。
///
/// 状态读回已是零就不写复位：规范要求初始化从复位态起，状态零即复位态。常态
/// 下固件刚在 ExitBootServices 回调里复位过这台设备——那一刀把屏上的固件面
/// 换成了占位图，少一次寄存器往返，占位图就少在线一会儿。设备状态非零
/// （别的驱动留着）才写复位并等它归零。
fn negotiate<D: Dev>(dev: &mut D, reset_cap: u32) -> bool {
    if dev.rd(vio::mmio::STATUS) != 0 {
        dev.wr(vio::mmio::STATUS, 0);
        let mut n = 0u32;
        while dev.rd(vio::mmio::STATUS) != 0 {
            n += 1;
            if n >= reset_cap {
                return false;
            }
        }
    }
    dev.wr(vio::mmio::STATUS, vio::ST_ACKNOWLEDGE | vio::ST_DRIVER);
    dev.wr(vio::mmio::DEV_FEAT_SEL, 0);
    let f0 = dev.rd(vio::mmio::DEV_FEAT);
    dev.wr(vio::mmio::DEV_FEAT_SEL, 1);
    let f1 = dev.rd(vio::mmio::DEV_FEAT);
    if f1 & vio::FEAT_VERSION_1 == 0 {
        return false;
    }
    dev.wr(vio::mmio::DRV_FEAT_SEL, 0);
    dev.wr(vio::mmio::DRV_FEAT, f0 & vio::FEAT_INDIRECT_DESC);
    dev.wr(vio::mmio::DRV_FEAT_SEL, 1);
    dev.wr(vio::mmio::DRV_FEAT, vio::FEAT_VERSION_1);
    let want = vio::ST_ACKNOWLEDGE | vio::ST_DRIVER | vio::ST_FEATURES_OK;
    dev.wr(vio::mmio::STATUS, want);
    dev.rd(vio::mmio::STATUS) == want // 设备撤 FEATURES_OK = 拒绝
}

/// 建控制队列 0（guifbd `vio_setup_queue` 同形）：档取 `min(QSIZE,
/// QueueNumMax)`，环页整清零，三址 LOW/HIGH 写入，`Q_READY=1` 回读验。
fn setup_queue<D: Dev>(dev: &mut D, ring: &mut [u8], ring_pa: u64) -> Option<vio::RingLayout> {
    if ring.len() < 4096 || ring_pa == 0 || ring_pa & 0xfff != 0 {
        return None;
    }
    dev.wr(vio::mmio::Q_SEL, 0);
    let qmax = dev.rd(vio::mmio::Q_NUM_MAX);
    if qmax < 2 || qmax > 4096 {
        return None;
    }
    let qsize = core::cmp::min(QSIZE, qmax as usize);
    let lay = vio::RingLayout::new(qsize)?;
    ring[..4096].fill(0);
    dev.wr(vio::mmio::Q_NUM, qsize as u32);
    dev.wr(vio::mmio::Q_READY, 0);
    for (lo, hi, pa) in [
        (vio::mmio::Q_DESC_LOW, vio::mmio::Q_DESC_HIGH, ring_pa),
        (vio::mmio::Q_AVAIL_LOW, vio::mmio::Q_AVAIL_HIGH, ring_pa + lay.avail_off as u64),
        (vio::mmio::Q_USED_LOW, vio::mmio::Q_USED_HIGH, ring_pa + lay.used_off as u64),
    ] {
        dev.wr(lo, pa as u32);
        dev.wr(hi, (pa >> 32) as u32);
    }
    dev.wr(vio::mmio::Q_READY, 1);
    if dev.rd(vio::mmio::Q_READY) != 1 {
        return None;
    }
    Some(lay)
}

/// 环内存的 volatile 读：设备在另一条线程里写 used 环与应答，经 `&[u8]` 的普通读会被
/// 编译器按「没有别名写者」提出循环外（`ring` 与 `dev` 是两个互不别名的 `&mut`）——
/// 2026-11-30 实靴抓到：第一条命令过后轮询永远读到旧值，等应答超时而设备其实已答
/// （中断状态位挂着）。所有设备写回面一律 volatile。
fn used_idx_now(ring: &[u8], lay: &vio::RingLayout) -> Option<u16> {
    let off = lay.used_off + 2;
    if off + 2 > ring.len() {
        return None;
    }
    // SAFETY: off + 2 在切片内；只读。
    Some(unsafe { core::ptr::read_volatile(ring.as_ptr().add(off) as *const u16) }.to_le())
}

/// 应答区 volatile 拷出（[`RESP_SZ`] 字节）。
fn resp_now(dma: &[u8], at: usize) -> Option<[u8; RESP_SZ]> {
    if at + RESP_SZ > dma.len() {
        return None;
    }
    let mut out = [0u8; RESP_SZ];
    for (k, b) in out.iter_mut().enumerate() {
        // SAFETY: at + k 在切片内；只读。
        *b = unsafe { core::ptr::read_volatile(dma.as_ptr().add(at + k)) };
    }
    Some(out)
}

/// 单条命令同步车：命令落 DMA 页 → 直链 [cmd | resp] 两描述符 → 发布 → 门铃
/// → 轮询 used.idx → 读 24 字节应答。`avail_idx` 是发布序号（自由运行 u16）。
fn cmd_sync<D: Dev>(
    dev: &mut D,
    ring: &mut [u8],
    lay: &vio::RingLayout,
    dma: &mut [u8],
    dma_pa: u64,
    avail_idx: &mut u16,
    cmd_bytes: &[u8],
    cmd_at: usize,
    resp_at: usize,
    poll_cap: u32,
    cap_ticks: u64,
    info: &mut FailInfo,
) -> Result<(), &'static str> {
    if dma_pa == 0 || cmd_at + cmd_bytes.len() > dma.len() || resp_at + RESP_SZ > dma.len() {
        return Err("dma");
    }
    dma[cmd_at..cmd_at + cmd_bytes.len()].copy_from_slice(cmd_bytes);
    let cmd_pa = dma_pa + cmd_at as u64;
    let resp_pa = dma_pa + resp_at as u64;
    if vio::put_desc(ring, lay, 0, cmd_pa, cmd_bytes.len() as u32, vio::DESC_F_NEXT, 1).is_none() {
        return Err("desc");
    }
    if vio::put_desc(ring, lay, 1, resp_pa, RESP_SZ as u32, vio::DESC_F_WRITE, 0).is_none() {
        return Err("desc");
    }
    let expect = avail_idx.wrapping_add(1);
    if vio::publish(ring, lay, 0).is_none() {
        return Err("publish");
    }
    *avail_idx = expect;
    dev.notify(0, ring, dma);
    let mut n = 0u32;
    // 等应答：有时基按时间帽（设备在 QEMU 的另一条线程里处理命令，宿主一忙就是毫秒级；
    // 按轮询次数封顶在快机器上只有几毫秒，会把「慢」误判成「坏」），没有时基才按轮询帽。
    let t0 = dev.ticks();
    // 两条帽必有一条能到：有时基（`t0` 非零且给了时间帽）按时间帽，否则按轮询帽。
    // 首版把两条帽写成互斥的两支，而「时基读零」的一支两边都不进——没有时钟的设备
    // 不应答就永远等下去（宿主测试里的假设备正是这样，测试进程空转到被杀）。
    let timed = cap_ticks != 0 && t0 != 0;
    loop {
        if used_idx_now(ring, lay) == Some(expect) {
            break;
        }
        let over = if timed {
            dev.ticks().wrapping_sub(t0) >= cap_ticks
        } else {
            n >= poll_cap
        };
        if over {
            info.polls = n;
            info.used = used_idx_now(ring, lay).unwrap_or(0xFFFF);
            info.status = dev.rd(vio::mmio::STATUS);
            info.isr = dev.rd(vio::mmio::INT_STATUS);
            info.qready = dev.rd(vio::mmio::Q_READY);
            info.qnum = dev.rd(vio::mmio::Q_NUM);
            info.rtype = if timed {
                0xEEEE_EEEE
            } else {
                u32::from_le_bytes([
                    dma[resp_at],
                    dma[resp_at + 1],
                    dma[resp_at + 2],
                    dma[resp_at + 3],
                ])
            };
            return Err("timeout");
        }
        n += 1;
    }
    // 整洁面：中断状态确认并 ACK（轮询模型——guifbd/vblk 同款）。
    let isr = dev.rd(vio::mmio::INT_STATUS);
    if isr != 0 {
        dev.wr(vio::mmio::INT_ACK, isr);
    }
    // 应答区 volatile 拷出后再判（设备写的字节，不许走普通读）。
    let Some(rb) = resp_now(dma, resp_at) else {
        return Err("dma");
    };
    let rtype = u32::from_le_bytes([rb[0], rb[1], rb[2], rb[3]]);
    info.rtype = rtype;
    info.used = used_idx_now(ring, lay).unwrap_or(0xFFFF);
    if matches!(vgp::parse_resp(&rb), Some(vgp::Resp::OkNodata(_))) {
        Ok(())
    } else if rtype == 0 {
        Err("resp-zero")
    } else {
        Err("resp-bad")
    }
}

/// 失败原因（自证行 `scanout=fail-<原因>`）：步名加错类。
fn why_for(step: &'static str, e: &'static str) -> &'static str {
    match (step, e) {
        ("create", "timeout") => "create-timeout",
        ("create", "resp-bad") => "create-resp-bad",
        ("create", "resp-zero") => "create-resp-zero",
        ("backing", "timeout") => "backing-timeout",
        ("backing", "resp-bad") => "backing-resp-bad",
        ("backing", "resp-zero") => "backing-resp-zero",
        ("transfer", "timeout") => "transfer-timeout",
        ("transfer", "resp-bad") => "transfer-resp-bad",
        ("transfer", "resp-zero") => "transfer-resp-zero",
        ("scanout", "timeout") => "scanout-timeout",
        ("scanout", "resp-bad") => "scanout-resp-bad",
        ("scanout", "resp-zero") => "scanout-resp-zero",
        ("flush", "timeout") => "flush-timeout",
        ("flush", "resp-bad") => "flush-resp-bad",
        ("flush", "resp-zero") => "flush-resp-zero",
        (_, "dma") => "dma-range",
        (_, "desc") => "desc",
        _ => "publish",
    }
}

/// 复起扫描输出（B10）。`ring`/`ring_pa` 是 virtqueue 页（4 KiB，页对齐），
/// `dma`/`dma_pa` 是命令/应答页，`cmd_at`/`resp_at` 是页内偏移（命令区至少 56
/// 字节、应答区至少 [`RESP_SZ`] 字节）；`fb_pa`/`stride`/`w`/`h` 是第 0 帧缓冲
/// （backing 单 entry 覆盖 `stride × h` 字节）。
///
/// 前置：`stride == w × 4`（packed——QEMU 侧资源 pixman 行距就是 `w × 4`）、
/// `w`/`h ≥ 16`（QEMU `virtio_gpu_do_set_scanout` 执法）、`stride × h ≤ u32::MAX`；
/// 不合 → [`Outcome::Skip`]。
#[cfg(test)]
pub fn attach<D: Dev>(
    dev: &mut D,
    ring: &mut [u8],
    ring_pa: u64,
    dma: &mut [u8],
    dma_pa: u64,
    cmd_at: usize,
    resp_at: usize,
    fb_pa: u64,
    w: u32,
    h: u32,
    stride: u32,
) -> Outcome {
    let mut why = "";
    let mut info = FailInfo::default();
    attach_why(dev, ring, ring_pa, dma, dma_pa, cmd_at, resp_at, fb_pa, w, h, stride, 0, &mut why, &mut info)
}

/// 同 [`attach`]，另给失败原因（`Ok` 与 `Skip` 时为空串；`Fail` 时是步名加错类，见 [`why_for`]）。
#[allow(clippy::too_many_arguments)]
pub fn attach_why<D: Dev>(
    dev: &mut D,
    ring: &mut [u8],
    ring_pa: u64,
    dma: &mut [u8],
    dma_pa: u64,
    cmd_at: usize,
    resp_at: usize,
    fb_pa: u64,
    w: u32,
    h: u32,
    stride: u32,
    cap_ticks: u64,
    why: &mut &'static str,
    info: &mut FailInfo,
) -> Outcome {
    *why = "";
    *info = FailInfo::default();
    if fb_pa == 0 || w < 16 || h < 16 || stride != w * 4 || (stride as u64) * (h as u64) > u32::MAX as u64 {
        return Outcome::Skip;
    }
    if attach_inner(dev, ring, ring_pa, dma, dma_pa, cmd_at, resp_at, fb_pa, w, h, stride, POLL_CAP, cap_ticks, RESET_CAP, why, info) {
        Outcome::Ok
    } else {
        if why.is_empty() {
            *why = "unknown";
        }
        Outcome::Fail
    }
}

#[allow(clippy::too_many_arguments)]
fn attach_inner<D: Dev>(
    dev: &mut D,
    ring: &mut [u8],
    ring_pa: u64,
    dma: &mut [u8],
    dma_pa: u64,
    cmd_at: usize,
    resp_at: usize,
    fb_pa: u64,
    w: u32,
    h: u32,
    stride: u32,
    poll_cap: u32,
    cap_ticks: u64,
    reset_cap: u32,
    why: &mut &'static str,
    info: &mut FailInfo,
) -> bool {
    if !negotiate(dev, reset_cap) {
        *why = "negotiate";
        return false;
    }
    let Some(lay) = setup_queue(dev, ring, ring_pa) else {
        *why = "queue";
        return false;
    };
    // 规范序：队列建制后才 DRIVER_OK（此后设备可消费 avail）。
    dev.wr(
        vio::mmio::STATUS,
        vio::ST_ACKNOWLEDGE | vio::ST_DRIVER | vio::ST_FEATURES_OK | vio::ST_DRIVER_OK,
    );
    let Some(fmt) = vgp::ramfb_fmt_to_gpu(vgp::RAMFB_FMT_BGRX) else {
        *why = "format";
        return false;
    };
    let fb_bytes = (stride as u64) * (h as u64);
    let mut idx: u16 = 0;
    let mut cmd = [0u8; 64];
    let full = vgp::Rect::new(0, 0, w, h);
    // ① RESOURCE_CREATE_2D。
    let Some(n) = vgp::encode_resource_create_2d(
        &mut cmd,
        &vgp::CtrlHdr::new(vgp::CMD_RESOURCE_CREATE_2D),
        &vgp::Create2d { resource_id: RES_ID, format: fmt, width: w, height: h },
    ) else {
        *why = "encode-create";
        return false;
    };
    if let Err(e) = cmd_sync(dev, ring, &lay, dma, dma_pa, &mut idx, &cmd[..n], cmd_at, resp_at, poll_cap, cap_ticks, info) {
        *why = why_for("create", e);
        return false;
    }
    // ② RESOURCE_ATTACH_BACKING（单 entry 连续段）。
    let entries = [vgp::MemEntry { addr: fb_pa, length: fb_bytes as u32 }];
    let Some(n) = vgp::encode_resource_attach_backing(
        &mut cmd,
        &vgp::CtrlHdr::new(vgp::CMD_RESOURCE_ATTACH_BACKING),
        RES_ID,
        &entries,
    ) else {
        *why = "encode-backing";
        return false;
    };
    if let Err(e) = cmd_sync(dev, ring, &lay, dma, dma_pa, &mut idx, &cmd[..n], cmd_at, resp_at, poll_cap, cap_ticks, info) {
        *why = why_for("backing", e);
        return false;
    }
    // ③ TRANSFER_TO_HOST_2D 整幅（offset 0 = backing 起点）——先传内容。
    let Some(n) = vgp::encode_transfer_to_host_2d(
        &mut cmd,
        &vgp::CtrlHdr::new(vgp::CMD_TRANSFER_TO_HOST_2D),
        &vgp::TransferToHost2d { r: full, offset: 0, resource_id: RES_ID },
    ) else {
        *why = "encode-transfer";
        return false;
    };
    if let Err(e) = cmd_sync(dev, ring, &lay, dma, dma_pa, &mut idx, &cmd[..n], cmd_at, resp_at, poll_cap, cap_ticks, info) {
        *why = why_for("transfer", e);
        return false;
    }
    // ④ SET_SCANOUT（scanout 0 指向该资源）——后切扫描源。
    let Some(n) = vgp::encode_set_scanout(
        &mut cmd,
        &vgp::CtrlHdr::new(vgp::CMD_SET_SCANOUT),
        &vgp::SetScanout { r: full, scanout_id: SCANOUT_ID, resource_id: RES_ID },
    ) else {
        *why = "encode-scanout";
        return false;
    };
    if let Err(e) = cmd_sync(dev, ring, &lay, dma, dma_pa, &mut idx, &cmd[..n], cmd_at, resp_at, poll_cap, cap_ticks, info) {
        *why = why_for("scanout", e);
        return false;
    }
    // ⑤ RESOURCE_FLUSH。
    let Some(n) = vgp::encode_resource_flush(
        &mut cmd,
        &vgp::CtrlHdr::new(vgp::CMD_RESOURCE_FLUSH),
        &vgp::ResourceFlush { r: full, resource_id: RES_ID },
    ) else {
        *why = "encode-flush";
        return false;
    };
    if let Err(e) = cmd_sync(dev, ring, &lay, dma, dma_pa, &mut idx, &cmd[..n], cmd_at, resp_at, poll_cap, cap_ticks, info) {
        *why = why_for("flush", e);
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const RING_PA: u64 = 0x4770_0000;
    const DMA_PA: u64 = 0x4770_1000;
    const CMD_AT: usize = 0;
    const RESP_AT: usize = 64;

    /// 假设备：寄存器按 QEMU 语义应答；门铃时消费 avail 环、按命令种类写应答
    /// 与 used 环。`regs` 键是规范偏移；`feat_ok` 门模拟设备撤 FEATURES_OK。
    struct FakeDev {
        regs: HashMap<usize, u32>,
        dma_pa: u64,
        kinds: Vec<u32>,
        /// 这些种类的命令回错误应答。
        reject: Vec<u32>,
        /// 应答后不推进 used.idx（设备卡住）。
        stall: bool,
        notify_count: u32,
        last_attach: Option<(u64, u32)>,
        last_create: Option<(u32, u32, u32, u32)>,
        /// 协商时撤回 FEATURES_OK（拒绝 VERSION_1）。
        drop_feat_ok: bool,
        /// 复位不应答（STATUS 不归零）。
        no_reset: bool,
        /// 驱动特性按页存（页 0、页 1）。
        drv_feats: [u32; 2],
        /// 状态寄存器写过几次、其中复位几次。
        status_writes_n: u32,
        resets: u32,
        /// 设备特性页 0 不给 INDIRECT_DESC。
        no_indirect: bool,
        /// STATUS 读过几次（复位等待帽的读数对账）。
        status_reads: u32,
        /// 时基：每次 `ticks()` 自增 `tick_step`（0 = 没有时钟）。
        tick: u64,
        tick_step: u64,
        /// 应答区全零（设备没写应答），但照常推进 used.idx。
        zero_resp: bool,
    }

    impl FakeDev {
        fn status_writes(&self) -> u32 {
            self.status_writes_n
        }
    }

    fn fake() -> FakeDev {
        let mut r = HashMap::new();
        r.insert(vio::mmio::MAGIC, vio::mmio::MAGIC_VAL);
        r.insert(vio::mmio::VERSION, 2);
        r.insert(vio::mmio::DEVICE_ID, vio::mmio::DEVICE_ID_GPU);
        r.insert(vio::mmio::Q_NUM_MAX, 16);
        r.insert(vio::mmio::STATUS, 0x7); // 固件驱动留下的 ACK|DRIVER|FEATURES_OK
        FakeDev {
            regs: r,
            dma_pa: DMA_PA,
            kinds: vec![],
            reject: vec![],
            stall: false,
            notify_count: 0,
            last_attach: None,
            last_create: None,
            drop_feat_ok: false,
            no_reset: false,
            drv_feats: [0; 2],
            status_writes_n: 0,
            resets: 0,
            no_indirect: false,
            status_reads: 0,
            tick: 0,
            tick_step: 0,
            zero_resp: false,
        }
    }

    impl Dev for FakeDev {
        fn rd(&mut self, off: usize) -> u32 {
            if off == vio::mmio::STATUS {
                self.status_reads += 1;
            }
            if off == vio::mmio::DEV_FEAT {
                // QEMU virtio-gpu 的设备特性：页 0 有 INDIRECT_DESC，页 1 有 VERSION_1。
                return match self.regs.get(&vio::mmio::DEV_FEAT_SEL) {
                    Some(&0) if !self.no_indirect => vio::FEAT_INDIRECT_DESC,
                    Some(&1) => vio::FEAT_VERSION_1,
                    _ => 0,
                };
            }
            *self.regs.get(&off).unwrap_or(&0)
        }
        fn wr(&mut self, off: usize, v: u32) {
            match off {
                vio::mmio::STATUS => {
                    self.status_writes_n += 1;
                    if v == 0 {
                        self.resets += 1;
                        if !self.no_reset {
                            self.regs.insert(off, 0);
                        }
                        return;
                    }
                    let mut s = v;
                    if s & vio::ST_FEATURES_OK != 0 {
                        let drv1 = self.drv_feats[1];
                        if self.drop_feat_ok || drv1 & vio::FEAT_VERSION_1 == 0 {
                            s &= !vio::ST_FEATURES_OK;
                        }
                    }
                    self.regs.insert(off, s);
                }
                vio::mmio::DRV_FEAT => {
                    // 设备只保留它有的位（页 0 INDIRECT_DESC、页 1 VERSION_1）。
                    match self.regs.get(&vio::mmio::DRV_FEAT_SEL).copied() {
                        Some(sel @ 0..=1) => {
                            let have = [vio::FEAT_INDIRECT_DESC, vio::FEAT_VERSION_1][sel as usize];
                            self.drv_feats[sel as usize] = v & have;
                        }
                        _ => {}
                    }
                }
                vio::mmio::INT_ACK => {
                    // 写 1 的位清掉中断状态（规范语义）。
                    let s = self.regs.get(&vio::mmio::INT_STATUS).copied().unwrap_or(0);
                    self.regs.insert(vio::mmio::INT_STATUS, s & !v);
                }
                _ => {
                    self.regs.insert(off, v);
                }
            }
        }
        fn ticks(&mut self) -> u64 {
            self.tick += self.tick_step;
            self.tick
        }
        fn notify(&mut self, q: u32, ring: &mut [u8], dma: &mut [u8]) {
            assert_eq!(q, 0, "只敲控制队列");
            self.notify_count += 1;
            let qsize = self.regs.get(&vio::mmio::Q_NUM).copied().unwrap_or(0) as usize;
            assert!(qsize.is_power_of_two() && qsize >= 2, "队列档 {qsize}");
            let lay = vio::RingLayout::new(qsize).unwrap();
            assert_eq!(self.regs.get(&vio::mmio::Q_READY), Some(&1), "门铃前队列已就绪");
            let status = self.regs.get(&vio::mmio::STATUS).copied().unwrap_or(0);
            assert_eq!(status & vio::ST_DRIVER_OK, vio::ST_DRIVER_OK, "门铃前 DRIVER_OK");
            let avail_idx = vio::get_u16(ring, lay.avail_off + 2).unwrap();
            let slot = (avail_idx.wrapping_sub(1)) % qsize as u16;
            let head = vio::get_u16(ring, lay.avail_off + 4 + 2 * slot as usize).unwrap() as usize;
            let desc = |i: usize| -> (u64, u32, u16, u16) {
                let o = lay.desc_off + i * vio::DESC_SZ;
                (
                    vio::get_u64(ring, o).unwrap(),
                    vio::get_u32(ring, o + 8).unwrap(),
                    vio::get_u16(ring, o + 12).unwrap(),
                    vio::get_u16(ring, o + 14).unwrap(),
                )
            };
            let (addr0, len0, fl0, next0) = desc(head);
            assert_eq!(fl0, vio::DESC_F_NEXT, "命令段 device-read 且带 NEXT");
            let (addr1, len1, fl1, next1) = desc(next0 as usize);
            assert_eq!(fl1, vio::DESC_F_WRITE, "应答段 device-write");
            assert_eq!(next1, 0, "末段收链");
            assert_eq!(len1 as usize, RESP_SZ);
            let cmd = dma[(addr0 - self.dma_pa) as usize..][..len0 as usize].to_vec();
            let cmd = cmd.as_slice();
            let kind = u32::from_le_bytes(cmd[0..4].try_into().unwrap());
            self.kinds.push(kind);
            let resp_at = (addr1 - self.dma_pa) as usize;
            dma[resp_at..resp_at + RESP_SZ].fill(0);
            let bad = self.reject.contains(&kind) || !vgp::is_cmd(kind);
            let resp_kind = if self.zero_resp {
                0
            } else if bad {
                vgp::RESP_ERR_UNSPEC
            } else {
                vgp::RESP_OK_NODATA
            };
            dma[resp_at..resp_at + 4].copy_from_slice(&resp_kind.to_le_bytes());
            if !vgp::is_cmd(kind) {
                return;
            }
            match kind {
                vgp::CMD_RESOURCE_CREATE_2D => {
                    let (_, c) = vgp::parse_resource_create_2d(cmd).unwrap();
                    self.last_create = Some((c.resource_id, c.format, c.width, c.height));
                }
                vgp::CMD_RESOURCE_ATTACH_BACKING => {
                    let (_, a) = vgp::parse_resource_attach_backing(cmd).unwrap();
                    assert_eq!(a.nr_entries, 1);
                    let e = vgp::parse_mem_entry(cmd, 0).unwrap();
                    self.last_attach = Some((e.addr, e.length));
                }
                vgp::CMD_TRANSFER_TO_HOST_2D => {
                    let (_, t) = vgp::parse_transfer_to_host_2d(cmd).unwrap();
                    assert_eq!((t.r.width, t.r.height, t.offset), (1088, 1920, 0));
                }
                vgp::CMD_SET_SCANOUT => {
                    let (_, s) = vgp::parse_set_scanout(cmd).unwrap();
                    assert_eq!((s.scanout_id, s.resource_id, s.r.width, s.r.height), (0, 1, 1088, 1920));
                }
                _ => {}
            }
            if self.stall {
                return;
            }
            let used_idx = vio::get_u16(ring, lay.used_off + 2).unwrap();
            let uslot = used_idx % qsize as u16;
            let o = lay.used_off + vio::USED_HDR + vio::USED_ENT * uslot as usize;
            ring[o..o + 4].copy_from_slice(&(head as u32).to_le_bytes());
            ring[o + 4..o + 8].copy_from_slice(&len1.to_le_bytes());
            ring[lay.used_off + 2..lay.used_off + 4].copy_from_slice(&used_idx.wrapping_add(1).to_le_bytes());
            // 设备顺手把 ISR 置起，驱动该 ACK。
            self.regs.insert(vio::mmio::INT_STATUS, 1);
        }
    }

    fn bufs() -> (Vec<u8>, Vec<u8>) {
        (vec![0xEEu8; 4096], vec![0xEEu8; 4096])
    }

    #[test]
    fn attach_runs_the_five_commands_in_order() {
        let mut dev = fake();
        let (mut ring, mut dma) = bufs();
        let out = attach(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, CMD_AT, RESP_AT, 0x4780_8000, 1088, 1920, 4352);
        assert_eq!(out, Outcome::Ok);
        assert_eq!(
            dev.kinds,
            vec![
                vgp::CMD_RESOURCE_CREATE_2D,
                vgp::CMD_RESOURCE_ATTACH_BACKING,
                vgp::CMD_TRANSFER_TO_HOST_2D,
                vgp::CMD_SET_SCANOUT,
                vgp::CMD_RESOURCE_FLUSH,
            ],
            "先传内容后切扫描源"
        );
        assert_eq!(dev.notify_count, 5);
        assert_eq!(dev.last_create, Some((1, vgp::FORMAT_B8G8R8X8_UNORM, 1088, 1920)));
        assert_eq!(dev.last_attach, Some((0x4780_8000, 4352 * 1920)));
        // 三址寄存器 = 环页 PA 与布局偏移；档 16；状态终值全四位。
        let lay = vio::RingLayout::new(16).unwrap();
        assert_eq!(dev.regs.get(&vio::mmio::Q_NUM), Some(&16));
        assert_eq!(dev.regs.get(&vio::mmio::Q_DESC_LOW).copied().unwrap_or(0) as u64, RING_PA);
        assert_eq!(dev.regs.get(&vio::mmio::Q_AVAIL_LOW).copied().unwrap_or(0) as u64, RING_PA + lay.avail_off as u64);
        assert_eq!(dev.regs.get(&vio::mmio::Q_USED_LOW).copied().unwrap_or(0) as u64, RING_PA + lay.used_off as u64);
        assert_eq!(dev.regs.get(&vio::mmio::Q_DESC_HIGH), Some(&0), "PA < 4 GiB 高字零");
        assert_eq!(dev.regs.get(&vio::mmio::STATUS).copied().unwrap_or(0) & 0xF, 0xF);
        assert_eq!(dev.regs.get(&vio::mmio::INT_STATUS), Some(&0), "ISR 已 ACK");
        assert_eq!(dev.drv_feats, [vio::FEAT_INDIRECT_DESC, vio::FEAT_VERSION_1], "页 0 收 INDIRECT_DESC（留给 guifbd 续用）、页 1 收 VERSION_1");
        // 收尾序恰发布契约那么多条：avail.idx、used.idx 与设备侧游标都停在这个数上。
        assert_eq!(dev.notify_count, u32::from(vio::LIVE_CTRL_PUBLISHED));
        assert_eq!(vio::get_u16(&ring, lay.avail_off + 2), Some(vio::LIVE_CTRL_PUBLISHED));
        assert_eq!(vio::used_idx(&ring, &lay), Some(vio::LIVE_CTRL_PUBLISHED));
        assert_eq!(dev.regs.get(&vio::mmio::STATUS).copied().unwrap_or(0), vio::ST_LIVE, "离开时设备活着，四位置满");
    }

    #[test]
    fn negotiate_leaves_an_already_reset_device_alone() {
        // 固件刚复位过（状态零）：一次复位写都不发。
        let mut dev = fake();
        dev.regs.insert(vio::mmio::STATUS, 0);
        assert!(negotiate(&mut dev, 1000));
        assert_eq!(dev.status_writes(), 2, "ACK|DRIVER、FEATURES_OK——没有复位那一次");
        assert_eq!(dev.resets, 0);
        // 设备不是零态（别的驱动留的）：先复位再协商。
        let mut dev = fake();
        assert!(negotiate(&mut dev, 1000));
        assert_eq!(dev.status_writes(), 3, "复位加两步");
        assert_eq!(dev.resets, 1);
        // 设备不给 INDIRECT_DESC：只收 VERSION_1，照常协商过。
        let mut dev = fake();
        dev.no_indirect = true;
        assert!(negotiate(&mut dev, 1000));
        assert_eq!(dev.drv_feats, [0, vio::FEAT_VERSION_1]);
    }

    #[test]
    fn attach_rejects_bad_geometry_with_skip() {
        let mut dev = fake();
        let (mut ring, mut dma) = bufs();
        let fb = 0x4780_8000u64;
        assert_eq!(attach(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, CMD_AT, RESP_AT, 0, 1088, 1920, 4352), Outcome::Skip);
        assert_eq!(attach(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, CMD_AT, RESP_AT, fb, 8, 1920, 32), Outcome::Skip, "宽小于 16");
        assert_eq!(attach(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, CMD_AT, RESP_AT, fb, 1088, 1920, 4353), Outcome::Skip, "非 packed 行距");
        assert!(dev.kinds.is_empty() && dev.notify_count == 0, "Skip 不碰设备");
    }

    #[test]
    fn attach_fails_when_a_command_is_rejected() {
        for bad in [vgp::CMD_RESOURCE_CREATE_2D, vgp::CMD_RESOURCE_ATTACH_BACKING, vgp::CMD_TRANSFER_TO_HOST_2D, vgp::CMD_SET_SCANOUT, vgp::CMD_RESOURCE_FLUSH] {
            let mut dev = fake();
            dev.reject.push(bad);
            let (mut ring, mut dma) = bufs();
            let out = attach(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, CMD_AT, RESP_AT, 0x4780_8000, 1088, 1920, 4352);
            assert_eq!(out, Outcome::Fail, "命令 {bad:#x} 被拒");
            assert_eq!(*dev.kinds.last().unwrap(), bad, "在被拒处停下，后续命令不发");
            assert_eq!(dev.kinds.len() as u32, [vgp::CMD_RESOURCE_CREATE_2D, vgp::CMD_RESOURCE_ATTACH_BACKING, vgp::CMD_TRANSFER_TO_HOST_2D, vgp::CMD_SET_SCANOUT, vgp::CMD_RESOURCE_FLUSH].iter().position(|k| *k == bad).unwrap() as u32 + 1);
        }
    }

    #[test]
    fn attach_fails_when_device_stalls_or_refuses() {
        // 设备不应答：等满帽 false（帽缩到 1000 让宿主测试秒级）。
        let mut dev = fake();
        dev.stall = true;
        let (mut ring, mut dma) = bufs();
        let mut why: &'static str = "";
        let mut info = FailInfo::default();
        assert!(!attach_inner(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, CMD_AT, RESP_AT, 0x4780_8000, 1088, 1920, 4352,
            1000, 1000, RESET_CAP, &mut why, &mut info));
        assert_eq!(why, "create-timeout", "首条命令等不到应答，停在这一步");
        assert_eq!(dev.kinds, vec![vgp::CMD_RESOURCE_CREATE_2D]);
        // 设备不认 VERSION_1 → 协商拒。
        let mut dev = fake();
        dev.drop_feat_ok = true;
        let (mut ring, mut dma) = bufs();
        assert_eq!(attach(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, CMD_AT, RESP_AT, 0x4780_8000, 1088, 1920, 4352), Outcome::Fail);
        assert!(dev.kinds.is_empty());
        // 复位不应答 → 走到帽 false。
        let mut dev = fake();
        dev.no_reset = true;
        let (_ring, _dma) = bufs();
        assert!(!negotiate(&mut dev, 1000), "复位不应答 → 走到帽");
        assert!(negotiate(&mut fake(), 1000), "正常设备协商过");
        // QueueNumMax 小：取设备的档（8 = 2 的幂）；1 直接拒。
        let mut dev = fake();
        dev.regs.insert(vio::mmio::Q_NUM_MAX, 8);
        let (mut ring, mut dma) = bufs();
        assert_eq!(attach(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, CMD_AT, RESP_AT, 0x4780_8000, 1088, 1920, 4352), Outcome::Ok);
        assert_eq!(dev.regs.get(&vio::mmio::Q_NUM), Some(&8));
        let mut dev = fake();
        dev.regs.insert(vio::mmio::Q_NUM_MAX, 1);
        let (mut ring, mut dma) = bufs();
        assert_eq!(attach(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, CMD_AT, RESP_AT, 0x4780_8000, 1088, 1920, 4352), Outcome::Fail);
    }

    #[test]
    fn attach_skips_on_bad_pages() {
        let mut dev = fake();
        let (mut ring, mut dma) = bufs();
        assert_eq!(attach(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, 4100, RESP_AT, 0x4780_8000, 1088, 1920, 4352), Outcome::Fail, "命令区越页：编不出就拒");
        assert!(dev.kinds.is_empty() && dev.notify_count == 0, "越页在协商前就拒——但不算 Skip（是 DMA 页布局坏了）");
        let (mut ring, mut dma) = bufs();
        assert_eq!(attach(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, 4000, RESP_AT, 0x4780_8000, 1088, 1920, 4352), Outcome::Ok, "命令区 4000 + 56 仍在页内");
        let (mut small_ring, mut dma) = bufs();
        small_ring.truncate(2048);
        assert_eq!(attach(&mut dev, &mut small_ring, RING_PA, &mut dma, DMA_PA, CMD_AT, RESP_AT, 0x4780_8000, 1088, 1920, 4352), Outcome::Fail, "环页不足");
    }

    #[test]
    fn scan_finds_gpu_and_classifies() {
        // 槽 0 空（读 0）、槽 1 是 virtio-blk（did 2）、槽 2 是 legacy GPU、槽 3 是 modern GPU。
        let rd = |base: usize, off: usize| -> u32 {
            let slot = (base - MMIO_BASE) / MMIO_STRIDE;
            match (slot, off) {
                (1, vio::mmio::MAGIC) | (2, vio::mmio::MAGIC) | (3, vio::mmio::MAGIC) => vio::mmio::MAGIC_VAL,
                (1, vio::mmio::DEVICE_ID) => vio::mmio::DEVICE_ID_BLOCK,
                (1, vio::mmio::VERSION) | (3, vio::mmio::VERSION) => 2,
                (2, vio::mmio::VERSION) => 1,
                (2, vio::mmio::DEVICE_ID) | (3, vio::mmio::DEVICE_ID) => vio::mmio::DEVICE_ID_GPU,
                _ => 0,
            }
        };
        assert_eq!(scan(rd), Scan::Legacy, "首 GPU 槽（槽 2）是旧式传输层 → Legacy，不再往后找");
        // 槽 2 不是 GPU 时找到槽 3 的 modern GPU。
        let rd3 = |base: usize, off: usize| -> u32 {
            let slot = (base - MMIO_BASE) / MMIO_STRIDE;
            match (slot, off) {
                (2, vio::mmio::MAGIC) | (3, vio::mmio::MAGIC) => vio::mmio::MAGIC_VAL,
                (2, vio::mmio::DEVICE_ID) => vio::mmio::DEVICE_ID_NETWORK,
                (3, vio::mmio::VERSION) => 2,
                (3, vio::mmio::DEVICE_ID) => vio::mmio::DEVICE_ID_GPU,
                _ => 0,
            }
        };
        assert_eq!(scan(rd3), Scan::Found(MMIO_BASE + 3 * MMIO_STRIDE));
        // 只有 legacy GPU → Legacy。
        let rd2 = |base: usize, off: usize| -> u32 {
            let slot = (base - MMIO_BASE) / MMIO_STRIDE;
            match (slot, off) {
                (0, vio::mmio::MAGIC) => vio::mmio::MAGIC_VAL,
                (0, vio::mmio::DEVICE_ID) => vio::mmio::DEVICE_ID_GPU,
                (0, vio::mmio::VERSION) => 1,
                _ => 0,
            }
        };
        assert_eq!(scan(rd2), Scan::Legacy);
        assert_eq!(scan(|_, _| 0), Scan::None);
        assert_eq!(scan(|_, o| if o == vio::mmio::MAGIC { 0x7472_6976 } else { 0 }), Scan::None, "全槽 virt 魔数但无 GPU（QEMU 空槽形态）");
    }

    #[test]
    fn constants_frozen() {
        assert_eq!((MMIO_BASE, MMIO_STRIDE, MMIO_SLOTS), (0x0A00_0000, 0x200, 32));
        assert_eq!(MMIO_BASE + MMIO_SLOTS * MMIO_STRIDE, 0x0A00_4000, "与 HAL VIRTIO_MMIO_LEN 同窗");
        assert_eq!(QSIZE, 16);
        assert_eq!(vgp::DEVICE_ID_GPU, 16);
        assert_eq!(vgp::ramfb_fmt_to_gpu(vgp::RAMFB_FMT_BGRX), Some(vgp::FORMAT_B8G8R8X8_UNORM));
        assert_eq!(vgp::CMD_TRANSFER_TO_HOST_2D_SZ, 56);
    }

    // ---- 对拍存活分诊补钉（2026-12-09）：队列几何、DMA 区间、两条帽与失败分类的恰等边界 ----
    //
    // 期望值手算。

    /// 真臂的寄存器访问：基址加字节偏移处的 32 位（宿主拿一块内存当「寄存器窗」）。
    #[test]
    fn mmio_dev_addresses_are_base_plus_byte_offset() {
        let mut regs = [0u32; 4];
        let mut dev = MmioDev { base: regs.as_mut_ptr() as usize };
        dev.wr(8, 0x1234_5678);
        assert_eq!(regs, [0, 0, 0x1234_5678, 0]);
        assert_eq!(dev.rd(8), 0x1234_5678);
        assert_eq!(dev.rd(0), 0);
    }

    /// 复位等待恰在帽上停：首次探测 1 次读，帽内再读 5 次；第 6 次循环读不再发。
    #[test]
    fn reset_wait_stops_at_the_cap() {
        let mut dev = fake();
        dev.no_reset = true;
        assert!(!negotiate(&mut dev, 5));
        assert_eq!(dev.status_reads, 6);
    }

    /// 建队的几道门各自独立：环页地址为零拒；QueueNumMax 下界含 2、上界含 4096。
    #[test]
    fn queue_geometry_gates_each_reject_on_its_own() {
        const FB: u64 = 0x4780_8000;
        let run = |dev: &mut FakeDev, ring_pa: u64| {
            let (mut ring, mut dma) = bufs();
            let mut why: &'static str = "";
            let mut info = FailInfo::default();
            let out = attach_why(dev, &mut ring, ring_pa, &mut dma, DMA_PA, CMD_AT, RESP_AT, FB, 1088, 1920, 4352, 0, &mut why, &mut info);
            (out, why, dev.kinds.len())
        };
        // 环页地址为零：协商过了（复位过一次）、建队拒，一条命令都不发。
        let mut dev = fake();
        assert_eq!(run(&mut dev, 0), (Outcome::Fail, "queue", 0));
        assert_eq!(dev.resets, 1, "协商确实走过");
        // QueueNumMax 恰 2：档取 2，五条命令照走完。
        let mut dev = fake();
        dev.regs.insert(vio::mmio::Q_NUM_MAX, 2);
        assert_eq!(run(&mut dev, RING_PA), (Outcome::Ok, "", 5));
        assert_eq!(dev.regs.get(&vio::mmio::Q_NUM), Some(&2));
        // 恰 4096 照收（档仍取 QSIZE = 16）；4097 拒。
        let mut dev = fake();
        dev.regs.insert(vio::mmio::Q_NUM_MAX, 4096);
        assert_eq!(run(&mut dev, RING_PA), (Outcome::Ok, "", 5));
        assert_eq!(dev.regs.get(&vio::mmio::Q_NUM), Some(&16));
        let mut dev = fake();
        dev.regs.insert(vio::mmio::Q_NUM_MAX, 4097);
        assert_eq!(run(&mut dev, RING_PA), (Outcome::Fail, "queue", 0));
    }

    /// DMA 区间的门含等号：命令区恰抵页尾（4040 + 56 = 4096）、应答区恰抵页尾
    ///（4072 + 24 = 4096）都合法；各越一字节拒。应答区放页首也合法。
    #[test]
    fn dma_ranges_accept_exact_fits_and_reject_one_past() {
        const FB: u64 = 0x4780_8000;
        let run = |cmd_at: usize, resp_at: usize| {
            let mut dev = fake();
            let (mut ring, mut dma) = bufs();
            let mut why: &'static str = "";
            let mut info = FailInfo::default();
            let out = attach_why(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, cmd_at, resp_at, FB, 1088, 1920, 4352, 0, &mut why, &mut info);
            (out, why)
        };
        assert_eq!(run(4040, 64), (Outcome::Ok, ""));
        assert_eq!(run(4041, 64), (Outcome::Fail, "dma-range"));
        assert_eq!(run(0, 4072), (Outcome::Ok, ""));
        assert_eq!(run(0, 4073), (Outcome::Fail, "dma-range"));
        assert_eq!(run(64, 0), (Outcome::Ok, ""), "应答区在页首");
    }

    /// 环与应答视图的界含等号：切片恰到读区末尾照读，短一字节 None。
    #[test]
    fn ring_and_dma_views_stop_exactly_at_the_slice_end() {
        let lay = vio::RingLayout::new(16).unwrap();
        let mut ring = vec![0u8; 4096];
        ring[lay.used_off + 2..lay.used_off + 4].copy_from_slice(&7u16.to_le_bytes());
        let end = lay.used_off + 4;
        assert_eq!(used_idx_now(&ring[..end], &lay), Some(7), "恰到切片尾");
        assert_eq!(used_idx_now(&ring[..end - 1], &lay), None, "短一字节");
        let dma = [0xABu8; 64];
        assert_eq!(resp_now(&dma[..64], 40), Some([0xAB; RESP_SZ]), "40 + 24 = 64 恰到尾");
        assert_eq!(resp_now(&dma[..63], 40), None);
    }

    /// 等应答的两条帽：有时基且给了时间帽按时间（每读一次走一格、帽 5：第 5 格超时，
    /// 此前走完 4 次轮询，诊断字形走「有时基」那支）；没给时间帽（0）或没有时基，都按
    /// 轮询帽（帽 7：恰在第 7 次轮询后超时，诊断字取自应答区——假设备应答后卡住时
    /// 应答区里已是它写的成功应答）。
    #[test]
    fn wait_ends_on_the_time_cap_only_with_a_clock_and_a_cap() {
        const FB: u64 = 0x4780_8000;
        let run = |stall: bool, step: u64, poll_cap: u32, cap_ticks: u64| {
            let mut dev = fake();
            dev.stall = stall;
            dev.tick_step = step;
            let (mut ring, mut dma) = bufs();
            let mut why: &'static str = "";
            let mut info = FailInfo::default();
            let ok = attach_inner(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, CMD_AT, RESP_AT, FB, 1088, 1920, 4352, poll_cap, cap_ticks, RESET_CAP, &mut why, &mut info);
            (ok, why, info.polls, info.rtype)
        };
        assert_eq!(run(true, 1, 1_000_000, 5), (false, "create-timeout", 4, 0xEEEE_EEEE));
        assert_eq!(run(true, 1, 7, 0), (false, "create-timeout", 7, vgp::RESP_OK_NODATA), "没给时间帽：按轮询帽");
        assert_eq!(run(true, 0, 7, 5), (false, "create-timeout", 7, vgp::RESP_OK_NODATA), "没有时基：按轮询帽");
        // 对照：设备应答时不等——一条命令一发即到，轮询数为零。
        assert_eq!(run(false, 1, 7, 5).0, true, "有时基、时间帽 5 格之内应答得到：Ok");
    }

    /// 失败分类：应答区全零（设备没写应答）是 resp-zero，错误应答是 resp-bad。
    #[test]
    fn zero_response_is_classified_apart_from_a_bad_one() {
        const FB: u64 = 0x4780_8000;
        let mut dev = fake();
        dev.zero_resp = true;
        let (mut ring, mut dma) = bufs();
        let mut why: &'static str = "";
        let mut info = FailInfo::default();
        let out = attach_why(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, CMD_AT, RESP_AT, FB, 1088, 1920, 4352, 0, &mut why, &mut info);
        assert_eq!((out, why, info.rtype), (Outcome::Fail, "create-resp-zero", 0));
        assert_eq!(dev.kinds.len(), 1, "在第一条命令处停");
        let mut dev = fake();
        dev.reject.push(vgp::CMD_RESOURCE_CREATE_2D);
        let (mut ring, mut dma) = bufs();
        let mut info = FailInfo::default();
        let out = attach_why(&mut dev, &mut ring, RING_PA, &mut dma, DMA_PA, CMD_AT, RESP_AT, FB, 1088, 1920, 4352, 0, &mut why, &mut info);
        assert_eq!((out, why, info.rtype), (Outcome::Fail, "create-resp-bad", vgp::RESP_ERR_UNSPEC));
    }
}
