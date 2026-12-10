//! berry-spawngeo —— spawn 几何前置门（A-2 自 berry-exec 抽取的纯函数面）。
//!
//! 语义源 = berry-exec `spawn_rootfs_elf` 的 process_create 前置段（迁出时
//! 逐字等价，勿漂移）——三段几何门，全部把「rootfs 输入面可达的坏值」从
//! **深处自陷**（vmar_map 才 Overlap/OutOfBounds 拒 → trap() 杀调用方 →
//! svcmgr 死 = watchdog 错杀 panic 连坐 halt）前置成 **Err 降级**：
//!
//! 1. **映幅帽** [`ELF_MAP_MAX`]（复盘雷 8）：`elf_head` 只挡 >2^39 野值，
//!    (16MiB, 2^39) 区间的合法巨段会走到 vmo_create 才 -ENOMEM → 自陷；
//!    span 属 rootfs **输入面**（非内核契约面），按解析侧同款契约降级。
//!    帽 = 内核 `VMO_MAX_SIZE`（16MiB）同值——真实 std 镜像 ~283KB 余量足。
//! 2. **栈顶前置**（对抗审查补，帽同族输入面）：映像顶 + 保护页 + 栈幅越
//!    `USER_TOP` 的 ELF（`elf_head` 只严格拒 vend > USER_TOP——贴顶映像
//!    本身合法可映）此前会走到 vmar_map 栈页才被 OutOfBounds 拒 → 自陷。
//!    `stack_pages == 0` 同拒（护全族调用方——manifest 域检 1..=64 之外的
//!    面，app-0 a-3 U3）；checked 链防巨值溢出绕检。
//! 3. **MMIO 窗口重叠前置**（对抗审查补，第三块几何约束）：[base,
//!    stack_end) 与 [mmio_va, +mmio_len) 相交即拒——PT_LOAD vaddr 落
//!    0x7000_0000 完全合法过既有界检，此前会走到 vmar_map 才 Overlap 拒
//!    → 自陷。窗口幅越界溢出（mmio_va+len 进位）同族保守拒。
//!
//! 纯函数纪律（berry-argv/berry-winplan 同款）：零 FFI 零 unsafe 零分配；
//! `base`/`len` 由调用方经 berry-loader 的 page_floor/page_ceil 算得后传入
//! （几何公式两侧单源在 loader，本 crate 不长第二套）。

// berry-virtio/berry-netproto 同款：非 test 构建无 std（workspace
// none-target 成员），host 测试构建放开 std（tests/ 独立 crate 本就带 std）。
#![cfg_attr(not(test), no_std)]

use berry_loader::{PAGE_SIZE, USER_TOP};

/// ELF 映幅帽 = 内核 `VMO_MAX_SIZE`（16MiB）同值（复盘雷 8 残留面；帽常量
/// 双侧同步纪律：改内核侧必同步此处）。
pub const ELF_MAP_MAX: u64 = 16 * 1024 * 1024;

/// [`crate::spawn_geometry`] 的拒绝原因（原 berry-exec 三段共用 `Err(())`
/// 不可分辨——外迁时枚举化供调用方/测试面区分，消费端行为零漂移：三类
/// 均走 Err 降级）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnGeoErr {
    /// 映像幅（page_ceil 后）超 [`ELF_MAP_MAX`]。
    SpanTooBig,
    /// stack_pages == 0，或映像顶+保护页+栈幅越 `USER_TOP` / checked 链溢出。
    StackOverflowTop,
    /// [base, stack_end) 与 [mmio_va, +mmio_len) 相交，或窗口端点溢出。
    MmioOverlap,
}

/// spawn 几何前置门（spawn_rootfs_elf 的 process_create 前置段，迁出时
/// 逐字等价）：三段任一失面即返对应原因；全过返栈带几何 [`SpawnGeoOk`]
/// （stack_end = 映像顶 + 保护页 + 栈幅——MMIO 重叠判定的实际上界，调用方
/// spawn 后续栈映射直接消费）。
///
/// - `base`/`len`：映像映射基/幅（page_floor/ceil 后值——几何公式单源在
///   berry-loader，此处只消费）；
/// - `stack_pages`：消费方参数（bsh 32/svcmgr 8，域检 1..=64 在 manifest
///   侧——本门护全族：0 与溢出同拒）；
/// - `mmio`：`Some((va, len))` = boot 授能窗口几何（berry-exec 侧经
///   vmo_get_size 取得——FFI 面留消费端，纯函数面参数化）；None = 无窗口
///   （第三段跳过）。
pub fn spawn_geometry(
    base: u64,
    len: u64,
    stack_pages: u64,
    mmio: Option<(u64, u64)>,
) -> Result<SpawnGeoOk, SpawnGeoErr> {
    if len > ELF_MAP_MAX {
        return Err(SpawnGeoErr::SpanTooBig);
    }
    // 原式逐字保真：checked_mul → (base+len+PAGE) checked_add（基址算术
    // 不设防面与 berry-exec 原值一致——elf_head 已把 base+len 帽在 USER_TOP
    // (2^39) 内，加法不溢出）；0 页/溢出/越顶三态同归 StackOverflowTop。
    let stack_end = match stack_pages
        .checked_mul(PAGE_SIZE)
        .and_then(|s| (base + len + PAGE_SIZE).checked_add(s))
    {
        Some(e) if stack_pages != 0 && e <= USER_TOP => e,
        _ => return Err(SpawnGeoErr::StackOverflowTop),
    };
    if let Some((mmio_va, mmio_len)) = mmio {
        let hit = match mmio_va.checked_add(mmio_len) {
            Some(me) => base < me && mmio_va < stack_end,
            None => true, // 窗口幅越界溢出：同族保守降级
        };
        if hit {
            return Err(SpawnGeoErr::MmioOverlap);
        }
    }
    Ok(SpawnGeoOk { stack_end })
}

/// 几何门全过产物：栈带末端（绝对 VA）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnGeoOk {
    /// 栈带末端 = base + len + 保护页 + 栈幅（调用方栈映射上界）。
    pub stack_end: u64,
}

/// 先触页的页几何（GUI 根修第二轮，自 berry-exec `prefault_pages` 外迁的
/// 纯面）：对 `[addr, addr+len)` 跨的**每一页**——首字节所在页到末字节所在
/// 页——按地址升序各调一次 `touch(page_addr)`。按窗的实际地址范围逐页走，
/// 不从缓冲起点切块：不对齐的 4096 字节窗跨两页，两页都要触（内核
/// `copy_to_user` 以 `access_ok` 逐页走查、缺叶即拒且不替用户态缺页；只触
/// 首字节所在页时第二页仍缺叶，第一次被内核写仍 -EFAULT）。`len == 0` 或
/// `addr+len` 进位 = 不触任何页（空窗/野值无缺页面）。
pub fn prefault_each_page(addr: usize, len: usize, mut touch: impl FnMut(usize)) {
    let ps = PAGE_SIZE as usize;
    if len == 0 {
        return;
    }
    let Some(end) = addr.checked_add(len) else {
        return;
    };
    let Some(ceil) = end.checked_add(ps - 1) else {
        return;
    };
    // 末字节所在页的下一页起点（左闭右开）；end 恰页对齐时不再多算一页。
    let last_end = ceil & !(ps - 1);
    let mut pa = addr & !(ps - 1);
    while pa < last_end {
        touch(pa);
        pa += ps;
    }
}

/// 只读形的单页先触：挥发读一次页首字节（不改内存）。给**交给内核去读**
/// 的源页用——读一次即走缺页供给，源页只需有可读叶（.rodata 页写不得）。
pub fn read_touch(pa: usize) {
    // SAFETY: pa 由 prefault_each_page 按调用方缓冲的地址范围算出（窗内某页的
    // 页首）；挥发读不改内存。
    unsafe {
        core::ptr::read_volatile(pa as *const u8);
    }
}

/// 只读形的先触页：对 `[addr, addr+len)` 跨的每一页 [`read_touch`] 一次（页
/// 几何同 [`prefault_each_page`]）。内核 `copy_from_user` 同样以 `access_ok`
/// 走查、缺叶即拒；空窗/野值不触任何页。
pub fn prefault_read_each_page(addr: usize, len: usize) {
    prefault_each_page(addr, len, read_touch);
}

/// 交给内核去读的源缓冲集（berry-exec `SpawnSpec` 的源字段镜像——berry-exec
/// 解包 SpawnSpec 后装成本结构交 [`prefault_sources`]）：内核从这些缓冲
/// `copy_from_user` 之前逐页先触。
#[derive(Debug, Clone, Copy)]
pub struct SpawnSources<'a> {
    /// argv0（cpio 名）。
    pub name: &'a [u8],
    /// argv[1..] 各参。
    pub args: &'a [&'a [u8]],
    /// 导出环境变量各串（KEY=VALUE）。
    pub env: &'a [&'a [u8]],
    /// stdin 喂料（feeder 模型；None = 无）。
    pub stdin_feed: Option<&'a [u8]>,
}

/// 源缓冲集的先触页枚举：按 name → args[0..] → env[0..] → stdin_feed 的序，
/// 对每一片跨的每一页调一次 `touch(page_addr)`；返回触过的页数（空片零页）。
/// 页几何单源 [`prefault_each_page`]；`touch` 由调用方给（berry-exec 传挥发
/// 读形的页闭包，host 测试传记录闭包）。
pub fn prefault_sources(src: &SpawnSources<'_>, mut touch: impl FnMut(usize)) -> usize {
    fn one(b: &[u8], touch: &mut dyn FnMut(usize)) -> usize {
        let mut n = 0usize;
        prefault_each_page(b.as_ptr() as usize, b.len(), |pa| {
            touch(pa);
            n += 1;
        });
        n
    }
    let t: &mut dyn FnMut(usize) = &mut touch;
    let mut n = one(src.name, t);
    for a in src.args {
        n += one(a, t);
    }
    for e in src.env {
        n += one(e, t);
    }
    if let Some(f) = src.stdin_feed {
        n += one(f, t);
    }
    n
}
