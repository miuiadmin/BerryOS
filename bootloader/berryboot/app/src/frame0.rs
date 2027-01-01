//! 第 0 帧（B3 到 B7、B12）：GOP 枚举分类、几何裁定、缓冲与 DMA 页分配、
//! 第 0 帧绘制、可见面清黑、自证行格式化。EBS 后的两步（ramfb 编程、
//! virtio-gpu 复起）分别在 `fwcfg_mmio` 与 `scanout`，本文件只持它们要的
//! 事实（[`Frame0`]）。
//!
//! 取舍（主会话已定）：装载器**不**以字节计数推条——第 0 帧的胶囊是空的，
//! `Renderer::new(w, h, stride_px)` 加一次 `initialize`；`logo_rect` 取版式
//! 里 wordmark 的矩形。这样 guifbd 接管时 `restore(layout, stride_px, 0)`
//! 无缝续画。版式与绘制器单源 `berry-bootprogress`，字模来自它引的
//! `berry-splashlogo`——两面像素出自同一份字模。
//!
//! 几何：有 display 键 → 目标宽 `(w0 + 31) & !31`、高 h（对齐规则与内核同源，
//! `bootcfg::align_width`）；无键 → 线性 GOP 的当前模式（真机面板原生，不切）。
//! 任何一步失败都降级：缓冲分配不出 → 无第 0 帧、`gop_*` 照今天的 GOP 事实。

use crate::bootcfg::{Geometry, BOOT_FACE_SPLASH, FB_FLAG_FB_IS_BLT_ONLY, FB_FLAG_LOGO_DRAWN};
use crate::efi_ext::{
    typed, EfiGopBlt, EfiGraphicsOutputBltPixel, EFI_ALLOCATE_MAX_ADDRESS, EFI_BLT_VIDEO_FILL,
};
use crate::GopFacts;
use berry_bootprogress::{Renderer, Rect};
use berry_efi::{
    EfiGraphicsOutputProtocol, EfiStatus, EFI_GRAPHICS_OUTPUT_PROTOCOL_GUID, EFI_LOADER_DATA,
    EFI_SUCCESS,
};
use core::ffi::c_void;

/// GOP 实例数帽（生产拓扑 2 块；真机 1 块——帽只防畸形）。
pub const GOP_MAX: u32 = 16;
/// EFI PixelFormat 的 BltOnly 值。
pub const PIXEL_BLT_ONLY: u32 = 3;

/// DMA 页布局（`AllocatePages(AllocateMaxAddress, EfiLoaderData, 2)`）：第一页是
/// virtqueue 整环（`scanout`），第二页放 virtio-gpu 的命令/应答与 fw_cfg 的 DMA
/// 描述符/ramfb 配置（互不重叠）。
pub const DMA_PAGES: usize = 2;
/// virtqueue 页偏移。
pub const DMA_RING_OFF: usize = 0;
/// virtio-gpu 命令区（≥ 56 B = TRANSFER_TO_HOST_2D）。
pub const DMA_CMD_OFF: usize = 4096;
/// virtio-gpu 应答区（24 B）。
pub const DMA_RESP_OFF: usize = 4096 + 64;
/// fw_cfg DMA 描述符（16 B）。
pub const DMA_FWCFG_DESC_OFF: usize = 4096 + 128;
/// ramfb 配置（28 B）。
pub const DMA_RAMFB_CFG_OFF: usize = 4096 + 144;

/// 一块 GOP 的事实（`QueryMode` 当前模式）。`pixels_per_scan_line`/`mode`/
/// `max_mode`/`frame_buffer_base` 是任务书 B4 要记下的事实（可见面几何与档数，
/// 取证用——自证行格式固定，不另打）。
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub struct GopFace {
    pub gop: *mut EfiGraphicsOutputProtocol,
    pub width: u32,
    pub height: u32,
    pub pixels_per_scan_line: u32,
    /// EFI PixelFormat 原值（3 = BltOnly）。
    pub format: u32,
    pub mode: u32,
    pub max_mode: u32,
    pub frame_buffer_base: u64,
}

/// GOP 普查结果（B4）。
#[derive(Clone, Copy, Default)]
pub struct GopSurvey {
    /// 实例数。
    pub faces: u32,
    /// 其中 BltOnly 的块数（可见面）。
    pub blt_only: u32,
    /// BltOnly 那块（可见面）——多块取第一块。
    pub visible: Option<GopFace>,
}

/// 枚举 GOP：`LocateHandleBuffer(ByProtocol)` → 逐句柄 `HandleProtocol` →
/// `QueryMode` 当前模式 → 按 `PixelFormat` 分派。`PixelBltOnly` 的是可见面
/// （记下几何与档数）；线性帧缓冲的块只数个数（事实由既有的 `LocateProtocol`
/// 路取——`gop:` 行与今天逐字节相同）。任何一步失败：已收到的照算，后面的不数。
pub fn survey_gops(bs: &berry_efi::EfiBootServices) -> GopSurvey {
    let mut s = GopSurvey::default();
    let mut n: usize = 0;
    let mut handles: *mut *mut c_void = core::ptr::null_mut();
    let r = unsafe {
        (bs.locate_handle_buffer)(
            berry_efi::EFI_LOCATE_BY_PROTOCOL,
            &EFI_GRAPHICS_OUTPUT_PROTOCOL_GUID as *const _ as *mut _,
            core::ptr::null_mut(),
            &mut n,
            &mut handles,
        )
    };
    if r != EFI_SUCCESS || handles.is_null() {
        return s;
    }
    for i in 0..n.min(GOP_MAX as usize) {
        let h = unsafe { *handles.add(i) };
        if h.is_null() {
            continue;
        }
        let mut iface: *mut c_void = core::ptr::null_mut();
        let r_hp = unsafe {
            (bs.handle_protocol)(h, &EFI_GRAPHICS_OUTPUT_PROTOCOL_GUID as *const _ as *mut _, &mut iface)
        };
        if r_hp != EFI_SUCCESS || iface.is_null() {
            continue;
        }
        let Some(face) = query_face(bs, iface as *mut EfiGraphicsOutputProtocol) else {
            continue;
        };
        s.faces += 1;
        if face.format == PIXEL_BLT_ONLY {
            s.blt_only += 1;
            if s.visible.is_none() {
                s.visible = Some(face);
            }
        }
    }
    // 句柄数组是固件分配的池——收口（V-5a 纪律）。
    unsafe { (bs.free_pool)(handles as *mut c_void) };
    s
}

/// `QueryMode` 当前模式；失败 `None`。`Info` 是固件分配的池，读完即
/// `FreePool`（banner 期 `gop:` 行同款纪律）。
fn query_face(bs: &berry_efi::EfiBootServices, gop: *mut EfiGraphicsOutputProtocol) -> Option<GopFace> {
    let g = unsafe { &*gop };
    if g.mode.is_null() {
        return None;
    }
    let m = unsafe { &*g.mode };
    let mut size = 0usize;
    let mut info: *mut berry_efi::EfiGraphicsOutputModeInfo = core::ptr::null_mut();
    let rq = unsafe { (g.query_mode)(gop, m.mode as usize, &mut size, &mut info) };
    if rq != EFI_SUCCESS || info.is_null() {
        return None;
    }
    let i = unsafe { &*info };
    let face = GopFace {
        gop,
        width: i.horizontal_resolution,
        height: i.vertical_resolution,
        pixels_per_scan_line: i.pixels_per_scan_line,
        format: i.pixel_format,
        mode: m.mode,
        max_mode: m.max_mode,
        frame_buffer_base: m.frame_buffer_base,
    };
    unsafe { (bs.free_pool)(info as *mut c_void) };
    Some(face)
}

/// 物理地址转可变切片（EFI 页表恒等映射 VA=PA；调用方保证 `[pa, pa + bytes)`
/// 是自己分配的常规内存）。
pub fn slice_mut(pa: u64, bytes: usize) -> &'static mut [u8] {
    if pa == 0 || bytes == 0 {
        return &mut [];
    }
    // SAFETY：调用方契约——pa 是 AllocatePages 出品的页基，bytes 不越界。
    unsafe { core::slice::from_raw_parts_mut(pa as *mut u8, bytes) }
}

/// 第 0 帧事实集：交接帧 `gop_*`/`fb_flags`/`fb_hz`/`logo_rect` 的来源，也是
/// EBS 后两步（ramfb、scanout）的输入。全零形 = 没有第 0 帧（老内核、无几何、
/// 分配失败）。
#[derive(Clone, Copy)]
pub struct Frame0 {
    /// 内核认 v4（PT_NOTE 读到且 ≥ 4）。
    pub v4: bool,
    /// `boot_face`（0 splash / 1 verbose / 2 headless）。
    pub face: u32,
    /// 目标几何（`None` = 定不出：无键且无线性 GOP）。
    pub geom: Option<Geometry>,
    /// `geom` 的率是否来自显示键的合法 `@Hz`（真值）；false = 回落 60。→ `fb_flags.bit3`。
    pub geom_hz_truth: bool,
    /// 第 0 帧缓冲 PA 与页数（0 = 未分配）。
    pub buf_pa: u64,
    pub buf_pages: usize,
    /// wordmark 包围盒 x、y、w、h（像素）。
    pub logo_rect: [u32; 4],
    /// 第 0 帧已画进缓冲（`fb_flags.bit0` 的来源）。
    pub logo_drawn: bool,
    /// 可见面是 BltOnly GOP（`fb_flags.bit2`）。
    pub blt_only: bool,
    /// `etc/ramfb` 项的 select 键（`None` = 无 ramfb 设备/无 fw_cfg）。
    pub ramfb_select: Option<u16>,
    /// fw_cfg 在位（QEMU 判据——scanout 只在有 fw_cfg 时做，真机零 MMIO 风险）。
    pub fwcfg_present: bool,
    /// PL011 PA confirmed by firmware, never inferred from an absent fw_cfg.
    pub uart_pa: u64,
    /// Zero unless PCI layout and explicit kernel KBD1 opt-in agree.
    pub keyboard: u64,
    /// EFI 配置表 FDT Blob PA（0 = 固件没递 DTB；#69 门控与 handoff 递内核）。
    pub fdt_pa: u64,
    /// DMA 两页的 PA（0 = 未分配）。
    pub dma_pa: u64,
    /// GOP 普查数（自证行）。
    pub faces: u32,
    pub blt: u32,
    /// 今天的线性 GOP 事实（`gop_*` 的回退值与 `gop:` 行同源）。
    pub gop_facts: GopFacts,
    /// 可见面（Blt 用）。
    pub visible: Option<GopFace>,
}

impl Frame0 {
    /// 无第 0 帧的空事实。
    pub fn empty(face: u32, gop_facts: GopFacts) -> Frame0 {
        Frame0 {
            v4: false,
            face,
            geom: None,
            geom_hz_truth: false,
            buf_pa: 0,
            buf_pages: 0,
            logo_rect: [0; 4],
            logo_drawn: false,
            blt_only: false,
            ramfb_select: None,
            fwcfg_present: false,
            uart_pa: 0,
            keyboard: 0,
            fdt_pa: 0,
            dma_pa: 0,
            faces: 0,
            blt: 0,
            gop_facts,
            visible: None,
        }
    }

    /// 几何裁定（B3）：有键取键；无键取线性 GOP 的当前模式（宽就是当前宽，
    /// 率取 60）。都没有 `None`。
    pub fn decide_geometry(display: Option<Geometry>, linear: &GopFacts) -> Option<Geometry> {
        match display {
            Some(g) => Some(g),
            None => {
                if linear.width == 0 || linear.height == 0 {
                    return None;
                }
                Geometry::new(linear.width, linear.height, 60)
            }
        }
    }

    /// `fb_hz`：有几何取几何的率，否则 60（内核有键仍以键为准）。
    pub fn fb_hz(&self) -> u32 {
        self.geom.map_or(60, |g| g.hz)
    }

    /// EBS 前写进交接帧的 `fb_flags`：只有可见面那一位是定局；`logo_drawn`
    /// 与 `fb_owned` 都取决于 EBS 后 ramfb 编程的结果（见 `final_boot` 的
    /// 终值补写）。
    pub fn fb_flags_pre_ebs(&self) -> u32 {
        let mut f = if self.blt_only { FB_FLAG_FB_IS_BLT_ONLY } else { 0 };
        if self.geom_hz_truth {
            f |= crate::bootcfg::FB_FLAG_FB_HZ_FROM_KEY;
        }
        f
    }

    /// EBS 后的 `fb_flags` 终值：ramfb 编程成功 → `fb_owned` 置位、画过就
    /// `logo_drawn` 置位；失败 → 两者都清零（内核走今天的路）。
    pub fn fb_flags_final(&self, ramfb_ok: bool) -> u32 {
        let mut f = self.fb_flags_pre_ebs();
        if ramfb_ok {
            f |= crate::bootcfg::FB_FLAG_FB_OWNED;
            if self.logo_drawn {
                f |= FB_FLAG_LOGO_DRAWN;
            }
        }
        f
    }

    /// 交接帧 `gop_*` 五元组：ramfb 编程成功 → 指向自取缓冲（格式 BGRx=1、
    /// 行距 `w × 4`）；否则今天的线性 GOP 事实（全零 = 缺席）。
    pub fn gop_handoff(&self, ramfb_ok: bool) -> GopFacts {
        match (ramfb_ok, self.geom) {
            (true, Some(g)) => GopFacts {
                fb_pa: self.buf_pa,
                width: g.width,
                height: g.height,
                stride: g.stride,
                format: 1,
            },
            _ => self.gop_facts,
        }
    }

    /// B5：分配第 0 帧缓冲——`AllocatePages(AllocateMaxAddress, EfiLoaderData,
    /// 页数, &addr)`，上限 `DRAM_WINDOW_MAX`（内核 1GiB 映射窗），大小 `stride × h`
    /// 向上取整页；整幅清零。这块就是交接帧 `gop_*` 要指的缓冲，也是 guifbd 要挂的 backing。
    pub fn alloc_buffer(bs: &berry_efi::EfiBootServices, geom: &Geometry) -> Option<(u64, usize)> {
        let pages = geom.pages();
        let mut pa: u64 = crate::DRAM_WINDOW_MAX;
        let r = unsafe { (bs.allocate_pages)(EFI_ALLOCATE_MAX_ADDRESS, EFI_LOADER_DATA as u32, pages, &mut pa) };
        if r != EFI_SUCCESS || pa == 0 || pa & 0xfff != 0 {
            return None;
        }
        slice_mut(pa, geom.bytes() as usize).fill(0);
        Some((pa, pages))
    }

    /// DMA 两页（ramfb 描述符与配置、virtio-gpu 环与命令/应答）——同样落进
    /// 内核 1GiB 映射窗（fw_cfg DMA 要 PA 已知的普通内存）。
    pub fn alloc_dma(bs: &berry_efi::EfiBootServices) -> Option<u64> {
        let mut pa: u64 = crate::DRAM_WINDOW_MAX;
        let r = unsafe { (bs.allocate_pages)(EFI_ALLOCATE_MAX_ADDRESS, EFI_LOADER_DATA as u32, DMA_PAGES, &mut pa) };
        if r != EFI_SUCCESS || pa == 0 || pa & 0xfff != 0 {
            return None;
        }
        slice_mut(pa, DMA_PAGES * 4096).fill(0);
        Some(pa)
    }

    /// 日志页（B8）：一页 `EfiLoaderData`，落进内核 1GiB 映射窗（内核 `loader_log_gate`
    /// 要 `[pa, pa+len)` 在物理内存窗内）。
    pub fn alloc_log_page(bs: &berry_efi::EfiBootServices) -> Option<u64> {
        let mut pa: u64 = crate::DRAM_WINDOW_MAX;
        let r = unsafe { (bs.allocate_pages)(EFI_ALLOCATE_MAX_ADDRESS, EFI_LOADER_DATA as u32, 1, &mut pa) };
        if r != EFI_SUCCESS || pa == 0 || pa & 0xfff != 0 {
            return None;
        }
        slice_mut(pa, 4096).fill(0);
        Some(pa)
    }

    /// B6：画第 0 帧——只在 splash 形；verbose/headless 形不画，缓冲保持全零。
    /// 版式装不下（`Renderer::new` 返 `None`）就不画、`logo_drawn` 保持假。
    pub fn paint(&mut self) {
        let Some(g) = self.geom else { return };
        if self.buf_pa == 0 || self.face != BOOT_FACE_SPLASH {
            return;
        }
        let fb = slice_mut(self.buf_pa, g.bytes() as usize);
        if let Some(r) = render_frame0(g.width as usize, g.height as usize, (g.stride / 4) as usize, fb) {
            self.logo_rect = r;
            self.logo_drawn = true;
        }
    }

    /// B7：清掉可见面上的固件文字——只在 splash 形、EBS 前。对 BltOnly 那块 `VideoFill`
    /// 清黑一次，返回是否清成。
    ///
    /// 徽标不上这块面。EBS 之后扫描输出随即换到第 0 帧缓冲（`scanout` 与 ramfb），徽标
    /// 在固件这块面上只活十几毫秒；而固件的 Blt 不是原子的一步——连发截屏抓到过只画了
    /// 第一个字母的一帧，接着徽标还要从可见面版式跳到目标几何的版式。清黑没有这两个
    /// 现象：屏上是黑底，到第 0 帧挂上扫描源才出徽标。
    pub fn clear_visible(&self) -> bool {
        if self.face != BOOT_FACE_SPLASH {
            return false; // verbose 形：固件文字屏原样留到 guifbd 接管
        }
        let Some(v) = self.visible else { return false };
        if v.width == 0 || v.height == 0 || v.width > 1 << 15 || v.height > 1 << 15 {
            return false;
        }
        let black = EfiGraphicsOutputBltPixel::from_rgb(0);
        gop_blt(
            v.gop,
            EFI_BLT_VIDEO_FILL,
            &black as *const _ as *mut EfiGraphicsOutputBltPixel,
            0,
            0,
            0,
            0,
            v.width as usize,
            v.height as usize,
            0,
        ) == Some(EFI_SUCCESS)
    }

    /// B12：自证行（verbose 形专用）：`frame0: <w>x<h> faces=<n> blt=<n>
    /// ms=<五段毫秒，逗号分隔> flush_ms=<n> ramfb=<ok|fail|na>
    /// scanout=<ok|skip|fail> note=<v4|v3> log=<字节数>`。小写、带冒号、不带
    /// ` ok`（与 `tools/markers.sh` 四张表互非子串——宿主测试钉板）。
    pub fn format_line(
        &self,
        l: &mut crate::Line<256>,
        ms: &[u32; crate::bootcfg::LOADER_MS_N],
        flush_ms: u32,
        ramfb: &str,
        scanout: &str,
        log_len: usize,
    ) {
        let (w, h) = self.geom.map_or((0, 0), |g| (g.width, g.height));
        l.push_str("frame0: ");
        l.push_u32_dec(w);
        l.push(b"x");
        l.push_u32_dec(h);
        l.push_str(" faces=");
        l.push_u32_dec(self.faces);
        l.push_str(" blt=");
        l.push_u32_dec(self.blt);
        l.push_str(" ms=");
        for i in 0..5 {
            if i != 0 {
                l.push(b",");
            }
            l.push_u32_dec(ms[i]);
        }
        l.push_str(" flush_ms=");
        l.push_u32_dec(flush_ms);
        l.push_str(" ramfb=");
        l.push(ramfb.as_bytes());
        l.push_str(" scanout=");
        l.push(scanout.as_bytes());
        l.push_str(" note=");
        l.push(if self.v4 { b"v4" } else { b"v3" });
        l.push_str(" log=");
        l.push_u32_dec(log_len as u32);
    }
}

/// 在 `fb`（跨距 `stride_px` 像素）上画第 0 帧：黑底、wordmark、空胶囊、0%。
/// 返回 wordmark 包围盒 x、y、w、h（像素）；版式装不下返 `None`。
pub fn render_frame0(width: usize, height: usize, stride_px: usize, fb: &mut [u8]) -> Option<[u32; 4]> {
    let mut r = Renderer::new(width, height, stride_px)?;
    r.initialize(fb);
    let wm: Rect = r.layout().wordmark;
    Some([wm.x as u32, wm.y as u32, wm.w as u32, wm.h as u32])
}

/// GOP `Blt`（`berry-efi` 的 `blt` 槽是 `*mut c_void`——这里转类型化绑定）。
/// 槽空返 `None`。
fn gop_blt(
    gop: *mut EfiGraphicsOutputProtocol,
    op: u32,
    buf: *mut EfiGraphicsOutputBltPixel,
    sx: usize,
    sy: usize,
    dx: usize,
    dy: usize,
    width: usize,
    height: usize,
    delta: usize,
) -> Option<EfiStatus> {
    let g = unsafe { &*gop };
    let blt: EfiGopBlt = typed(g.blt)?;
    // SAFETY：GOP 协议槽签名按 UEFI 规范 §12.9；缓冲由调用方保证覆盖源矩形。
    Some(unsafe { blt(gop, buf, op, sx, sy, dx, dy, width, height, delta) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bootcfg::{BOOT_FACE_VERBOSE, FB_FLAG_FB_OWNED, LOADER_MS_N};
    use crate::Line;

    fn facts() -> GopFacts {
        GopFacts { fb_pa: 0x4c7a_0000, width: 800, height: 600, stride: 3200, format: 1 }
    }

    #[test]
    fn geometry_decision() {
        let d = Geometry::new(1080, 1920, 60).unwrap();
        assert_eq!(Frame0::decide_geometry(Some(d), &facts()), Some(d), "有键取键（对齐后 1088）");
        let g = Frame0::decide_geometry(None, &facts()).unwrap();
        assert_eq!((g.width, g.height, g.stride, g.hz), (800, 600, 3200, 60), "无键取线性 GOP 当前模式");
        assert!(Frame0::decide_geometry(None, &GopFacts::ABSENT).is_none());
        // 线性 GOP 几何超界也 None。
        let big = GopFacts { fb_pa: 1, width: 40_000, height: 100, stride: 160_000, format: 1 };
        assert!(Frame0::decide_geometry(None, &big).is_none());
    }

    #[test]
    fn handoff_values_follow_ramfb_outcome() {
        let mut f = Frame0::empty(BOOT_FACE_SPLASH, facts());
        f.v4 = true;
        f.geom = Some(Geometry::new(1080, 1920, 60).unwrap());
        f.buf_pa = 0x4780_8000;
        f.logo_drawn = true;
        f.blt_only = true;
        assert_eq!(f.fb_hz(), 60);
        assert_eq!(f.fb_flags_pre_ebs(), FB_FLAG_FB_IS_BLT_ONLY, "EBS 前只定可见面位");
        assert_eq!(f.fb_flags_final(true), FB_FLAG_FB_IS_BLT_ONLY | FB_FLAG_FB_OWNED | FB_FLAG_LOGO_DRAWN);
        assert_eq!(f.fb_flags_final(false), FB_FLAG_FB_IS_BLT_ONLY, "ramfb 失败：owned 与 drawn 都清");
        let ok = f.gop_handoff(true);
        assert_eq!((ok.fb_pa, ok.width, ok.height, ok.stride, ok.format), (0x4780_8000, 1088, 1920, 4352, 1));
        assert_eq!(f.gop_handoff(false).fb_pa, 0x4c7a_0000, "失败回退今天的 GOP 事实");
        // verbose 形：paint() 不画，logo_drawn 恒假（这里按 paint 的结果置回）。
        f.face = BOOT_FACE_VERBOSE;
        f.logo_drawn = false;
        assert_eq!(f.fb_flags_final(true), FB_FLAG_FB_IS_BLT_ONLY | FB_FLAG_FB_OWNED);
        // 无几何 + ramfb 成功也不可能（没有缓冲就不会编程）：gop_* 回退。
        let e = Frame0::empty(BOOT_FACE_SPLASH, GopFacts::ABSENT);
        assert_eq!(e.gop_handoff(true).fb_pa, 0);
        assert_eq!(e.fb_hz(), 60);
    }

    #[test]
    fn render_frame0_paints_wordmark_and_reports_rect() {
        // 800×600：与 berry-bootprogress 的版式测试同数（wordmark 474×115 @ (163,171)——紧致 bbox 474）。
        let mut fb = vec![0xEEu8; 3200 * 600];
        let r = render_frame0(800, 600, 800, &mut fb).unwrap();
        assert_eq!(r, [163, 171, 474, 115]);
        // 黑底（X 字节 0xFF）、wordmark 区有白点、胶囊槽色在位（条 @ (120,400) 560×24）。
        assert_eq!(&fb[..4], &[0, 0, 0, 0xFF]);
        let px = |x: usize, y: usize| -> [u8; 4] { fb[(y * 800 + x) * 4..(y * 800 + x) * 4 + 4].try_into().unwrap() };
        let whites = (171..286).flat_map(|y| (163..637).map(move |x| (x, y))).filter(|(x, y)| px(*x, *y) == [0xFF, 0xFF, 0xFF, 0xFF]).count();
        assert!(whites > 10_000, "wordmark 白点数 {whites}");
        assert_eq!(px(400, 412), [0x2E, 0x2A, 0x2A, 0xFF], "条中线是槽色");
        assert_eq!(px(10, 10), [0, 0, 0, 0xFF]);
        // 装不下的屏返 None。
        assert!(render_frame0(320, 240, 320, &mut [0u8; 320 * 240 * 4]).is_none());
        // 切片短了不 panic（绘制器纪律）。
        let mut tiny = vec![0u8; 64];
        assert!(render_frame0(800, 600, 800, &mut tiny).is_some());
    }

    #[test]
    fn paint_respects_face_and_buffer() {
        let mut f = Frame0::empty(BOOT_FACE_SPLASH, facts());
        f.geom = Some(Geometry::new(800, 600, 60).unwrap());
        f.paint();
        assert!(!f.logo_drawn, "无缓冲不画");
        // 分配不到真页：宿主用 Vec 模拟一块缓冲——只验几何门与形态门。
        f.buf_pa = 0;
        f.face = BOOT_FACE_VERBOSE;
        f.paint();
        assert!(!f.logo_drawn);
    }

    #[test]
    fn dma_layout_is_disjoint_and_in_two_pages() {
        assert!(DMA_RING_OFF + 4096 <= DMA_CMD_OFF);
        assert!(DMA_CMD_OFF + 56 <= DMA_RESP_OFF);
        assert!(DMA_RESP_OFF + 24 <= DMA_FWCFG_DESC_OFF);
        assert!(DMA_FWCFG_DESC_OFF + 16 <= DMA_RAMFB_CFG_OFF);
        assert!(DMA_RAMFB_CFG_OFF + 28 <= DMA_PAGES * 4096);
        assert_eq!(DMA_PAGES * 4096, 8192);
    }

    fn markers() -> Vec<String> {
        // 五张表的字面量从 tools/markers.sh 现读（单源），不手抄。
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tools/markers.sh");
        let src = std::fs::read_to_string(path).expect("读 tools/markers.sh");
        let mut out = Vec::new();
        for name in ["MARKERS", "ROOTFS_MARKERS", "RX_MARKERS", "ECO_MARKERS", "ARM_MARKERS"] {
            let start = src.find(&format!("{name}=(")).expect(name);
            let rest = &src[start + name.len() + 2..];
            let end = rest.find(')').unwrap();
            // 引号串就是元素（元素内不得含引号——markers.sh 的元素约束）；
            // 引号之间的碎片只有空白与续行符。
            for part in rest[..end].split('"') {
                let p = part.trim();
                if p.is_empty() || p == "\\" || p.chars().all(|c| c == '\\' || c.is_whitespace()) {
                    continue;
                }
                out.push(p.to_string());
            }
        }
        out
    }

    #[test]
    fn frame0_line_is_not_a_marker_substring_either_way() {
        let ms_table = markers();
        // 自证读到了真表：五表合计 32+56+3+52+1 = 144 条（markers.sh 自检行的计数口径）。
        assert_eq!(ms_table.len(), 144, "五表条数");
        assert!(ms_table.iter().any(|m| m == "FBSERVE ok"));
        assert!(ms_table.iter().any(|m| m == "rootfs hello"));
        let mut l = Line::<256>::new();
        let mut f = Frame0::empty(BOOT_FACE_SPLASH, facts());
        f.v4 = true;
        f.geom = Some(Geometry::new(1080, 1920, 60).unwrap());
        f.faces = 2;
        f.blt = 1;
        let ms: [u32; LOADER_MS_N] = [0, 3, 12, 58, 61, 0];
        f.format_line(&mut l, &ms, 1, "ok", "ok", 412);
        let line = String::from_utf8(l.buf[..l.n].to_vec()).unwrap();
        assert_eq!(line, "frame0: 1088x1920 faces=2 blt=1 ms=0,3,12,58,61 flush_ms=1 ramfb=ok scanout=ok note=v4 log=412");
        assert!(line.starts_with("frame0: ") && !line.contains(" ok"), "小写、带冒号、不带空格-ok");
        // 四种结局、有无几何、v3/v4 都要互非子串。
        let mut variants = Vec::new();
        for (ramfb, scan, v4) in [("ok", "ok", true), ("fail", "skip", true), ("na", "fail", false), ("fail", "fail", false)] {
            for g in [Some(Geometry::new(1080, 1920, 60).unwrap()), None, Some(Geometry::new(800, 600, 90).unwrap())] {
                for ms in [[0, 0, 0, 0, 0, 0], [u32::MAX; 6], [120, 450, 2300, 5800, 5850, 0]] {
                    let mut l = Line::<256>::new();
                    let mut f = Frame0::empty(BOOT_FACE_SPLASH, facts());
                    f.v4 = v4;
                    f.geom = g;
                    f.faces = 16;
                    f.blt = 16;
                    f.format_line(&mut l, &ms, u32::MAX, ramfb, scan, 2048);
                    variants.push(String::from_utf8(l.buf[..l.n].to_vec()).unwrap());
                }
            }
        }
        for v in &variants {
            for m in &ms_table {
                assert!(!v.contains(m.as_str()), "'{m}' 是自证行的子串：{v}");
                assert!(!m.contains(v.as_str()), "自证行是 '{m}' 的子串：{v}");
            }
        }
        // 最大形也在 256 字节内（不截断）。
        let longest = variants.iter().map(|v| v.len()).max().unwrap();
        assert!(longest < 255, "{longest}");
    }

    // ---- 对拍存活分诊补钉（2026-12-09）：画与清黑的门各自独立、几何界含等号 ----
    //
    // 期望值手算。

    /// paint 的两道门各自独立：有缓冲、splash 形才画；缺缓冲、或有缓冲但非 splash 都不画。
    #[test]
    fn paint_needs_both_a_buffer_and_the_splash_face() {
        let mut f = Frame0::empty(BOOT_FACE_SPLASH, facts());
        f.geom = Some(Geometry::new(800, 600, 60).unwrap());
        f.paint();
        assert!(!f.logo_drawn, "无缓冲不画");
        // 有缓冲但 verbose 形：不画，缓冲一字节不动。
        let mut fb = vec![0xEEu8; 3200 * 600];
        f.buf_pa = fb.as_mut_ptr() as usize as u64;
        f.face = BOOT_FACE_VERBOSE;
        f.paint();
        assert!(!f.logo_drawn, "非 splash 形不画");
        assert!(fb.iter().all(|&b| b == 0xEE), "缓冲没被碰");
        // 两个门都过：真画（宿主拿一块堆内存当帧缓冲）——黑底、条中线是槽色、
        // wordmark 包围盒入账（与 render_frame0 的读数同数）。
        f.face = BOOT_FACE_SPLASH;
        f.paint();
        assert!(f.logo_drawn);
        assert_eq!(f.logo_rect, [163, 171, 474, 115]);
        assert_eq!(&fb[..4], &[0, 0, 0, 0xFF], "黑底");
        assert_eq!(&fb[(412 * 800 + 400) * 4..][..4], &[0x2E, 0x2A, 0x2A, 0xFF], "条中线是槽色");
    }

    /// 假 Blt 看到的参数：操作码、宽、高，以及源/目的坐标与 delta 是否有非零。
    static BLT_OP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
    static BLT_W: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static BLT_H: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static BLT_STRAY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// 假 Blt 的返回值（EFI 状态码）。
    static BLT_RET: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    unsafe extern "C" fn fake_blt(
        _: *mut EfiGraphicsOutputProtocol,
        _: *mut EfiGraphicsOutputBltPixel,
        op: u32,
        sx: usize,
        sy: usize,
        dx: usize,
        dy: usize,
        width: usize,
        height: usize,
        delta: usize,
    ) -> EfiStatus {
        use std::sync::atomic::Ordering::SeqCst;
        BLT_OP.store(op as usize, SeqCst);
        BLT_W.store(width, SeqCst);
        BLT_H.store(height, SeqCst);
        BLT_STRAY.store(sx | sy | dx | dy | delta != 0, SeqCst);
        BLT_RET.load(SeqCst)
    }

    unsafe extern "C" fn stub_query_mode(
        _: *mut EfiGraphicsOutputProtocol,
        _: usize,
        _: *mut usize,
        _: *mut *mut berry_efi::EfiGraphicsOutputModeInfo,
    ) -> EfiStatus {
        EFI_SUCCESS
    }

    fn fake_gop(blt: *mut c_void) -> EfiGraphicsOutputProtocol {
        EfiGraphicsOutputProtocol {
            query_mode: stub_query_mode,
            set_mode: core::ptr::null_mut(),
            blt,
            mode: core::ptr::null(),
        }
    }

    fn blt_face(gop: &mut EfiGraphicsOutputProtocol, width: u32, height: u32) -> GopFace {
        GopFace { gop, width, height, pixels_per_scan_line: 0, format: PIXEL_BLT_ONLY, mode: 0, max_mode: 1, frame_buffer_base: 0 }
    }

    /// 可见面清黑：只在 splash 形；几何界含等号（宽高非零、不过 2^15）；整幅 VideoFill，
    /// 清成与否随 Blt 的返回值；Blt 槽空算没清成。
    #[test]
    fn clear_visible_fills_the_whole_visible_face_only_in_the_splash_face() {
        use std::sync::atomic::Ordering::SeqCst;
        let mut gop = fake_gop(fake_blt as *mut c_void);
        let mut f = Frame0::empty(BOOT_FACE_SPLASH, facts());
        assert!(!f.clear_visible(), "没有可见面");
        assert_eq!(BLT_OP.load(SeqCst), usize::MAX, "没可见面不调 Blt");
        f.visible = Some(blt_face(&mut gop, 800, 600));
        assert!(f.clear_visible());
        assert_eq!((BLT_OP.load(SeqCst), BLT_W.load(SeqCst), BLT_H.load(SeqCst)), (EFI_BLT_VIDEO_FILL as usize, 800, 600));
        assert!(!BLT_STRAY.load(SeqCst), "源/目的坐标与 delta 全零");
        // Blt 报错：没清成。
        BLT_RET.store(berry_efi::EFI_INVALID_PARAMETER, SeqCst);
        assert!(!f.clear_visible());
        BLT_RET.store(EFI_SUCCESS, SeqCst);
        // 几何界：零宽/零高/越过 2^15 都不清（读数停在上一回的 800 × 600）；恰 2^15 照清。
        for (w, h) in [(0u32, 600u32), (800, 0), ((1 << 15) + 1, 600), (800, (1 << 15) + 1)] {
            f.visible = Some(blt_face(&mut gop, w, h));
            assert!(!f.clear_visible(), "{w}x{h}");
            assert_eq!((BLT_W.load(SeqCst), BLT_H.load(SeqCst)), (800, 600), "拒掉的几何不调 Blt");
        }
        f.visible = Some(blt_face(&mut gop, 1 << 15, 1 << 15));
        assert!(f.clear_visible(), "恰 2^15 含在界内");
        assert_eq!((BLT_W.load(SeqCst), BLT_H.load(SeqCst)), (1 << 15, 1 << 15));
        // verbose 形：固件文字屏原样留，不调 Blt。
        f.face = BOOT_FACE_VERBOSE;
        f.visible = Some(blt_face(&mut gop, 800, 600));
        assert!(!f.clear_visible());
        assert_eq!(BLT_W.load(SeqCst), 1 << 15, "verbose 形不调 Blt");
        // Blt 槽空：没清成、不炸。
        let mut bare = fake_gop(core::ptr::null_mut());
        f.face = BOOT_FACE_SPLASH;
        f.visible = Some(blt_face(&mut bare, 800, 600));
        assert!(!f.clear_visible());
    }
}
