//! berry-kernel —— BerryOS 内核镜像。
//!
//! Phase 2a Step 6（里程碑）：两内核任务在 CNTV 定时器上**抢占式分时**。`on_irq_tick`
//! 经 IRQ 派发槽被调，做真 `tick`（减 slice_left）+ 归 0 则 `pick_next` + `switch`。
//! task_a/task_b 是**忙循环**（不 yield）——A/B 交替**纯由 timer slice 驱动**，即里程碑
//! 原文「两个内核任务在定时器上分时」。按时间节流（现行 CANARY_PERIOD=15s，探针族退役刀 2026-11-19；历史值 100/10000——每 50 次打一行 `switches=N` 金丝雀（liveness）。
//! 异常向量已装（HAL `trap`）；panic handler 输出消息 + 位置（file:line:col）（G0 判据），
//! CPU 异常寄存器/ESR/FAR dump 在 HAL `trap::exception_sync`。
#![no_std]
#![no_main]

extern crate alloc;

// ABI 常量层（生成文件）：`tools/abi.toml` 单源——syscall/handle 经 pub use
// 转发消费；冻结位全量在册（未消费位 + 0x35 在册未实现号）故整体豁免 dead_code。
#[allow(dead_code)]
mod abi_gen;
mod aspace;
mod bench; // B-0：内核微基准 + churn 泄漏金丝雀（docs/基准与压力测试设计-v1.0.md）
mod bootparams; // G5 内核半：etc/boot-params.toml 消费端（§1.6-补）
mod bootface; // 开机双模式：开机事件环（256 条 BootRec）——内核里程碑与用户态投递的真值源
mod channel;
mod cbox;
mod cprng; // Wave 0 W0-8c：内核 ChaCha20 CSPRNG（0x89 cprng_draw） // 黑匣子崩溃记录表（plans/cbox/design.md——异常 fatal 路 RAM 镜像 + 排液）
mod dtb;
mod scmi_exec;
mod platform_cpu;
mod dpg; // G4-1：demand paging 内核机制自喂闭环（docs/G4按需调页实施设计草案-v1.0.md）
mod event;
mod handle;
mod handoff; // V-0b 刀 3：BerryBoot 交接协议双镜像（const assert 执法，消费随刀 4 起）
mod heap;
mod klog; // 阶段五第 14 步：klog! 宏（[ns][I|W|E] 整行单 PRINT_LOCK 窗发射）
mod kstack; // Wave 0 W0-8b：带 4KiB 硬件未映射守卫页的高半内核栈分配器（TTBR1 L1[2]）
mod ktest;
mod linear_console;
mod usb_console;
mod native_storage;
mod mem; // GUI-0：本仓 mem* 整数版覆写（内核 SIMD-free 合同 builtins 半边）
mod mm;
mod pi;
mod prefault; // 系统调用入口的用户缓冲预缺页（按需装载进程的缓冲先供页再进处理函数）
mod process;
mod rtc; // 波一刀 B：壁钟注入面（fw_cfg opt/berry/rtc → CLOCK_REALTIME）
mod splash; // boot splash：FB ok → 桌面首帧的进度可视（黑屏止血）
// splash_pct.rs 与 splash_logo.rs 是生成件（tools/gen_splash_pct.py、gen_splash_logo.py），
// 自 2026-11-30 起不再由内核直接编入：字模单源是 user/berry-splashlogo（按路径引入这两个
// 文件），内核经 berry-bootprogress 的绘制器用字模，装载器与 guifbd 同吃一份。
mod suspend; // 1.1/S3-a：冻结令牌对象（process_suspend handler 配对）
mod syscall;
mod sysver; // VER：版本身份 VMO（运行时查询面——boot 编译期成像 + 第 9 插只读交付）
mod telemetry;
mod user;
mod vdso; // W3-Q106：vDSO 数据页（clock_read MONOTONIC 零 syscall 化内核半）
mod vmar;
mod vmo;

use berry_mm::va::{phys_to_virt, PAGE_SIZE};
use heap::SlabHeap;

/// G-eco 入机侧：boot 期装载的 rootfs 原字节（fw_cfg / DTB 双源合一产物）。
/// 消费点随下一步「包只读 VMO 交 svcmgr bootstrap」；boot 单线程写、之后
/// 只读，不进并发路径。
static mut ROOTFS: Option<RootfsBuf> = None;

/// rootfs 源缓冲形态。handoff/dtb 路**零拷贝借片**——源已页钉 DRAM
/// （BerryBoot AllocatePages 的 EfiLoaderData / boot 保留区），EBS 后内核
/// 即 owner，整档 to_vec 是纯浪费；fw_cfg 路 fw_cfg 无 RAM 副本，必须整读
/// 进堆（冷启 RAM 完整，`berry_rootface::MAX_VOL` 帽内单块可达）。不统一 to_vec 的硬理由：
/// 内核堆大对象 = 单块连续 buddy 块（heap.rs 整页路径），21.3MiB rootfs 在
/// EFI 路的固件碎块 + blob 自占 20.4MiB 地形下结构性拿不到 order-13 对齐
/// 块（C-2c smoke-image 实踩 boot panic）；借片 + VMO 逐页 commit 两路皆
/// 碎片免疫。A1-3b 起第三形态 **Assembled**：fw_cfg 多卷路（40MB+ blob）
/// boot 期就逐 chunk 拼装进 VMO——堆大单块形态整体绕开（A1-1 地形墙的正解）。
enum RootfsBuf {
    Borrowed(&'static [u8]),
    Owned(alloc::vec::Vec<u8>),
    /// fw_cfg 多卷拼装产物（A1-3b）：装载终点 = 单一 VMO（Σ ≤ 128MiB，A1-2
    /// 帽内），消费面与另两源归一（cpio walk 视图不变，berry-exec/svcmgr
    /// 零改动）。逻辑字节长（Σ 卷 size）仅供打点——VMO 容量页对齐含尾零
    /// 页，cpio walk 靠 TRAILER!!! 自终止不依赖精确尾（G-eco-c 口径）。
    Assembled(vmo::Vmo, usize),
}

impl RootfsBuf {
    fn len(&self) -> usize {
        match self {
            RootfsBuf::Borrowed(b) => b.len(),
            RootfsBuf::Owned(v) => v.len(),
            RootfsBuf::Assembled(_, n) => *n,
        }
    }

    /// G5：boot-params 查找源视图（`bootparams::scan` 消费——三形态归一：
    /// 借片/堆整档字节直读，VMO 拼装件按逻辑长（非页对齐容量）只读 read）。
    fn params_src(&self) -> bootparams::Src<'_> {
        match self {
            RootfsBuf::Borrowed(b) => bootparams::Src::Bytes(b),
            RootfsBuf::Owned(v) => bootparams::Src::Bytes(v),
            RootfsBuf::Assembled(v, n) => bootparams::Src::Vmo(v, *n),
        }
    }
}

/// rootfs 大小上限——与 `vmo_create` 的 32MiB 同口径（no-panic：巨 blob 的
/// 分配 abort 是 boot 期可触发 panic，超限降级为「无 rootfs」存活）。
/// A1-3b 起语义拆分（帽分家，容量工程前置-A1 §3.1）：本帽 = **单卷帽**
/// （fw_cfg 单具名文件/单暂存块面，mkcpio `--split 32` 产链契约）；
/// 多卷总量另见 [`berry_rootface::TOTAL_MAX`]。
/// W3-Q85 起常量单源在 `berry_rootface::MAX_VOL`（host 可测纯面——四判定门
/// 表驱动钉板）；此处 re-export 维持既有引用路径零改动。

/// fw_cfg 多卷**总量帽**（A1-3b）——拼装终点单一 VMO，须 ≤ A1-2 的
/// `VMO_MAX_SIZE`（128MiB，syscall.rs）同口径；Σ 超帽 = 产链违约，拒收
/// 降级（boot 期无 panic 纪律）。W3-Q85 起判定与常量单源
/// `berry_rootface::TOTAL_MAX`（本文件不再持有本地绑定）。
/// fw_cfg 多卷逐 chunk 拼装的堆暂存块（A1-3b）——4MiB = order 10 单块，
/// 冷启/常态地形均稳定可得（C-2c 实证 13.8MiB order 12 冷启可达，本块更
/// 低一档）；**堆峰 = 单 chunk 非全 blob**（40MB+ = order 15 > MAX_ORDER 13
/// 的堆单块结构性不可得，A1-1 地形墙的装载侧执法）。
const ROOTFS_CHUNK: usize = 4 << 20;

/// 全局分配器：内核 slab 堆（小对象走 slab，大对象走整页）。
#[global_allocator]
static ALLOC: SlabHeap = SlabHeap::new();

/// 把 `core::fmt` 格式串直接打到 UART（无缓冲、逐字节）——panic 消息/位置用。
struct UartWriter;

impl core::fmt::Write for UartWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        berry_hal_aarch64::uart_puts(s.as_bytes());
        Ok(())
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    use core::fmt::Write;
    // G0 判据：panic 必须有人可读的 dump。消息 + file:line:col。
    // （CPU 异常的寄存器/PC/ESR/FAR dump 另走 HAL `trap::exception_sync`。）
    let _ = writeln!(UartWriter, "\nKERNEL PANIC");
    if let Some(loc) = info.location() {
        let _ = writeln!(UartWriter, "  at {}:{}:{}", loc.file(), loc.line(), loc.column());
    }
    // PanicMessage 实现了 Display（1.95 起 message() 不再返回 Option）。
    let _ = writeln!(UartWriter, "  {}", info.message());
    // 语义声明〔f4 F9〕：SMP 下 halt 只停当核——fail-loud 是消息级非系统
    // 级，他核续跑直至外部收杀（G3-4b 首跑双 panic ~60s 间隔实录）；系统
    // 级停机不归本 handler（后续 kill criteria 面）。续跑只对不再取锁的
    // 路径成立：panic 时本核若持着 `ALLOC_LOCK`（重入检查命中的形），对核
    // 下一次取它即关中断自旋。
    berry_hal_aarch64::halt();
}

/// 字节流 → 只读装载 VMO（handoff/dtb/fw_cfg 单卷三源共用，G-eco 第二刀
/// 原路径：create+commit+write 三连，页模型零新变体——物理不连续无碍，
/// vmo_read 按页走 direct map）。boot-only 直构面，失败 = expect（与既有
/// 同款：此阶段堆/帧已自证可用，失败属不可达病态）。
fn rootfs_bytes_to_vmo(bytes: &[u8]) -> vmo::Vmo {
    let mut vmo = vmo::Vmo::create(bytes.len()).expect("main: rootfs Vmo create");
    let committed = vmo.size(); // create 已页对齐
    vmo.commit(mm::frames(), 0, committed)
        .expect("main: rootfs Vmo commit");
    vmo.write(0, bytes).expect("main: rootfs Vmo write");
    vmo
}

/// fw_cfg 多卷装载（A1-3b，容量工程前置-A1 §3.2）——`opt/berry/rootfs0..9`
/// 连续前缀（首个缺席序号止；其后卷忽略——mkcpio `--split` 产卷恒连续，
/// 中断 = 产链形态，按前缀收）→ **VMO 逐页拼装**：逐卷 `SeqRead` 顺序续读
/// 4MiB chunk → `Vmo::write` 到递增 offset。堆峰 = 单 chunk（ROOTFS_CHUNK，
/// 地形免疫——A1-1 地形墙的装载侧执法）；VMO 逐页 commit 物理不连续无碍
/// （A1-2 帽 128MiB 内）。
///
/// 两帽执法（§3.1 帽分家）：单卷 ≤ [`berry_rootface::MAX_VOL`]（产链契约）、Σ ≤
/// [`berry_rootface::TOTAL_MAX`]。rootfs0 缺席 → `None`（调用方回落旧名单单卷整读，
/// [`ROOTFS_NAME`] 原路）；卷在位但帽越/空卷/拼装对账不符 → 也 `None`
/// （整源降级为「无 rootfs」存活，boot 期无 panic 纪律）。
/// 装载卷数打点（P1 治理：多卷常态后「几卷在装」是分卷线第一诊断量；
/// boot 单线程写、打点后只读——与 ROOTFS 槽同款 SAFETY 论证）。
static mut ROOTFS_VOLS_LOADED: u32 = 1;

fn fwcfg_rootfs_multivol() -> Option<RootfsBuf> {
    use berry_hal_aarch64::fwcfg;

    // 发现：连续前缀（rootfs0 缺席 = 非多卷形态，直接回落）。
    let mut vols: alloc::vec::Vec<fwcfg::FileEntry> = alloc::vec::Vec::new();
    let mut total: usize = 0;
    for i in 0..fwcfg::ROOTFS_VOLS {
        let Some(e) = fwcfg::rootfs_volume(i) else { break };
        let sz = e.size as usize;
        // 单卷帽 + 总量帽 + 溢出守卫（mkcpio --split 32 产链契约；Σ 超帽 =
        // 递送面违约，与单卷帽同降级语义）——判定律单源
        // `berry_rootface::vol_admit`（W3-Q85 host 钉板：判序/恰帽/溢出/
        // Σ 域全表）。
        match berry_rootface::vol_admit(sz, total) {
            berry_rootface::VolOutcome::Admit(t) => total = t,
            berry_rootface::VolOutcome::Reject => return None,
        }
        vols.push(e);
    }
    if vols.is_empty() {
        return None;
    }

    // 拼装：VMO 一次性建+commit（页模型与单卷路 create/commit/write 三连
    // 同形——commit 逐页出帧清零、write 逐 chunk 覆写；40MB+ 走本路才是
    // 设计意图，≤32MiB 单卷走旧名单路不进此处）。
    let mut vmo = vmo::Vmo::create(total).ok()?;
    vmo.commit(mm::frames(), 0, vmo.size()).ok()?;
    let mut chunk = alloc::vec![0u8; ROOTFS_CHUNK];
    let mut off: usize = 0;
    for vol in &vols {
        let mut rd = fwcfg::SeqRead::open(vol)?;
        loop {
            let n = rd.read(&mut chunk);
            if n == 0 {
                break;
            }
            vmo.write(off, &chunk[..n]).ok()?;
            off += n;
        }
    }
    // 对账：实拼字节 == Σ 卷 size（SeqRead 项尾守卫的调用侧执法——差值
    // 即拼装错位，整源降级不裸奔半截 blob）——谓词单源
    // `berry_rootface::assembly_matches`（W3-Q85）。
    if !berry_rootface::assembly_matches(off, total) {
        return None;
    }
    // SAFETY: boot 单线程写入后只读（打点消费）。
    unsafe { *(&raw mut ROOTFS_VOLS_LOADED) = vols.len() as u32 };
    Some(RootfsBuf::Assembled(vmo, total))
}

/// GUI P2：从 fw_cfg `opt/berry/display` 读 `WxH[@Hz]`；缺席/畸形 = None。
/// 只接受 ASCII 十进制；字符串项可能带 NUL/空白，统一 trim 后再拆。
/// 刀1（刷新率体系规范 §4-1）：@Hz 率域不再丢弃——语法层校验 1..=1000，
/// 非法 loud 回退 60 + `DISP hz fail` 诊断行（语义层档位归属校验归
/// guifbd 软面板——档位表单源，内核不自造集合）。
/// 返回 `(w, h, hz, hz_truth)`：第四元 = `@Hz` 是否显式且合法（面板节拍真值）。
/// false = 率缺席/非法回落 60——boost 帧周期不得把回落当真值去压制 form 的面板能力
/// （与 bootloader `parse_display_with_truth` 同律，交接帧经 `fb_flags.bit3` 传递）。
fn display_mode_req() -> Option<(u32, u32, u16, bool)> {
    use berry_hal_aarch64::fwcfg;
    let e = fwcfg::find_file("opt/berry/display")?;
    if e.size == 0 || e.size as usize > berry_dmface::MAX_ITEM_BYTES {
        return None;
    }
    let mut buf = [0u8; berry_dmface::MAX_ITEM_BYTES];
    if !fwcfg::read_to(&e, &mut buf[..e.size as usize]) {
        return None;
    }
    let s = core::str::from_utf8(&buf[..e.size as usize]).ok()?;
    let s = s.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
    let (s, hz_s) = match s.split_once('@') {
        Some((g, h)) => (g, Some(h)),
        None => (s, None),
    };
    let (w, h) = s.split_once('x')?;
    let (hz, hz_truth) = match hz_s {
        None => (60, false),
        Some(t) => match t.parse::<u16>() {
            Ok(v) if (1..=1000).contains(&v) => (v, true),
            _ => {
                berry_hal_aarch64::uart_puts(b"DISP hz fail\n");
                (60, false)
            }
        },
    };
    Some((w.parse().ok()?, h.parse().ok()?, hz, hz_truth))
}

/// fw_cfg 字符串项读入 + trim（display_mode_req 同款纪律：NUL/空白剥壳），
/// 交闭包消费（无分配、无拷回——&str 借用不外逸）。缺席/空/超 32B/
/// 非 UTF-8 = None。
fn fwcfg_trimmed<R>(name: &str, f: impl FnOnce(&str) -> R) -> Option<R> {
    use berry_hal_aarch64::fwcfg;
    let e = fwcfg::find_file(name)?;
    if e.size == 0 || e.size > 32 {
        return None;
    }
    let mut buf = [0u8; 32];
    if !fwcfg::read_to(&e, &mut buf[..e.size as usize]) {
        return None;
    }
    let s = core::str::from_utf8(&buf[..e.size as usize]).ok()?;
    Some(f(s.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace())))
}

/// 刀2（刷新率体系规范 §5 配置面）：fw_cfg 软面板三旋钮 → boot VMO 尾插
/// 域 7/8 LE u64 对（位布局 = guiproto `softpanel::PanelCfg::pack_domains`
/// 手镜像，host 对拍钉板——内核不依赖用户态 crate）：
/// `opt/berry/panel-model` = `tiered|tiered:vrr|freerange|freerange:per_frame`
/// （缺省 tiered；刀6 起 `tiered:vrr` 抬 A8 LFC 门位、`freerange:per_frame`
/// 开 P6 逐帧扫描形态——FreeRange 仿真恒 vrr capable）、
/// `opt/berry/panel-mode` = `free|det|det:SEED`（缺省 free；HOST_LOCK 在册
/// 未接线——刀3 仲裁器，本刀不收）、`opt/berry/panel-fault` =
/// `D,J,S` 十进制 CSV（丢帧千分比 0..=1000 / 抖动 ns / 切档丢帧 0..=16）。
/// 非法值 loud 回退缺省 + `PANEL … fail` 诊断行（DISP hz fail 同款）；
/// 零域 = 缺省态（旧 guifbd 只读前 56B 无扰动，add-only 尾插纪律）。
/// 任一旋钮非缺省时打 `PANEL cfg …` 证据行（宿主探针取证面）。
fn panel_cfg_req() -> (u64, u64) {
    use berry_hal_aarch64::uart_puts;
    // model：0=Tiered 1=FreeRange；刀6 后缀 = per_frame(bit48) + vrr(bits49-50)。
    let (mut model, mut model_name) = (0u64, b"tiered".as_slice());
    let (mut per_frame, mut vrr) = (0u64, 0u64);
    if let Some((m, pf, vr)) = fwcfg_trimmed("opt/berry/panel-model", |s| match s {
        "tiered" => (0u64, 0u64, 0u64),
        "tiered:vrr" => (0, 0, 1),
        "freerange" => (1, 0, 1),
        "freerange:per_frame" => (1, 1, 1),
        _ => {
            uart_puts(b"PANEL model fail\n");
            (0, 0, 0)
        }
    }) {
        model = m;
        per_frame = pf;
        vrr = vr;
        // 名字含 vrr 维度：tiered 与 tiered:vrr 行为差一整条 LFC 面，
        // 证据行必须可分辨（run6 教训：二元匹配打成同名的 model=tiered）。
        model_name = match (m, pf, vr) {
            (1, 1, _) => b"freerange:per_frame".as_slice(),
            (1, 0, _) => b"freerange".as_slice(),
            (0, 1, _) => b"tiered:per_frame".as_slice(), // Tiered 位被忽略（值域防御显示）
            (0, 0, 1) => b"tiered:vrr".as_slice(),
            _ => b"tiered".as_slice(),
        };
    }
    // mode：0=FREE 2=DET（+seed）；det:SEED 形收种子，SEED 非法整旋钮回退。
    let (mut mode, mut seed) = (0u64, 0u64);
    let mut mode_name = b"free".as_slice();
    if let Some((m, sd)) = fwcfg_trimmed("opt/berry/panel-mode", |s| match s {
        "free" => (0u64, 0u64),
        "det" => (2, 0),
        s if s.starts_with("det:") => match s[4..].parse::<u32>() {
            Ok(v) => (2, v as u64),
            Err(_) => {
                uart_puts(b"PANEL mode fail\n");
                (0, 0)
            }
        },
        _ => {
            uart_puts(b"PANEL mode fail\n");
            (0, 0)
        }
    }) {
        mode = m;
        seed = sd;
        if m == 2 {
            mode_name = b"det";
        }
    }
    // fault：D,J,S 严格三字段（多余字段/越界/非数字 = 整旋钮回退零）。
    let (mut drop_pm, mut jitter, mut sw) = (0u64, 0u64, 0u64);
    let mut fault_seen = false;
    if let Some(vals) = fwcfg_trimmed("opt/berry/panel-fault", |s| {
        let mut parts = s.split(',');
        let (a, b, c, tail) =
            (parts.next(), parts.next(), parts.next(), parts.next());
        if let (Some(a), Some(b), Some(c), None) = (a, b, c, tail) {
            if let (Ok(d), Ok(j), Ok(w)) =
                (a.parse::<u16>(), b.parse::<u32>(), c.parse::<u8>())
            {
                if d <= 1000 && w <= 16 {
                    return (d as u64, j as u64, w as u64);
                }
            }
        }
        uart_puts(b"PANEL fault fail\n");
        (0, 0, 0)
    }) {
        fault_seen = true;
        (drop_pm, jitter, sw) = vals;
    }
    // 证据行：任一非缺省才打（探针取证面；无 `ok` 形态——不撞在册标记）。
    // d7 刀6 位（bit48 per_frame / bits49-50 vrr）与 guiproto pack 同拍。
    let d7 = model | (mode << 8) | (seed << 16) | (per_frame << 48) | (vrr << 49);
    let d8 = drop_pm | (jitter << 16) | (sw << 48);
    if d7 != 0 || d8 != 0 {
        uart_puts(b"PANEL cfg model=");
        uart_puts(model_name);
        uart_puts(b" mode=");
        uart_puts(mode_name);
        if mode == 2 {
            uart_puts(b" seed=");
            berry_hal_aarch64::uart_put_dec(seed);
        }
        if fault_seen && (drop_pm != 0 || jitter != 0 || sw != 0) {
            uart_puts(b" drop=");
            berry_hal_aarch64::uart_put_dec(drop_pm);
            uart_puts(b" jit=");
            berry_hal_aarch64::uart_put_dec(jitter);
            uart_puts(b" sw=");
            berry_hal_aarch64::uart_put_dec(sw);
        }
        uart_puts(b"\n");
    }
    (d7, d8)
}

/// 内核 Rust 入口（由 HAL boot asm 的 `br rust_main` 调用——2b-1 起高半入口）。
/// C-ABI 约定（ADR #18），符号名与 asm 精确匹配；首参 = 入口 x0（boot asm 的
/// x19 抢救）——**双语义**（V-1a 分流）：EFI 路 = BerryHandoff PA（BerryBoot
/// `br entry`，按 BRYH magic 认领，`handoff::probe`）；QEMU `-kernel` 路 =
/// DTB PA/0（G-eco 入机侧，`dtb::boot_probe`）。
#[no_mangle]
pub extern "C" fn rust_main(boot_x0: usize) -> ! {
    // 2b-1：注入 direct map 基址——必须先于任何 phys_to_virt 消费者（mm/heap）。
    berry_mm::va::set_kernel_va_base(berry_hal_aarch64::KERNEL_VA_BASE);
    berry_hal_aarch64::init();
    // 开机事件环首条 KERNEL_ENTRY（契约 §6.1）：入口即打——装载器五条按本条的
    // 时戳锚式回推转录（probe 之后、handoff 被 move 走之前）。零频探针靴时戳
    // 按 0（bootface::now_ns 的除零防护）。
    let entry_t_ns = bootface::now_ns();
    bootface::post_at(berry_telface::STAGE_KERNEL_ENTRY, 0, entry_t_ns);
    // VER-01 第一档：构建标识——版本（Cargo workspace version）+ git 短哈希
    // + dirty 位（build.rs 注入）。marker "BerryOS boot" 子串保持冻结（追加
    // 后缀不前置——smoke -qF 零漂移）。标识字节取 sysver::git_ident()（定宽存放，
    // 不再是这里的变长字面量——内核 ELF 排布不随标识长度动；打出的字节同前）。
    berry_hal_aarch64::uart_puts(b"BerryOS boot ");
    berry_hal_aarch64::uart_puts(env!("CARGO_PKG_VERSION").as_bytes());
    berry_hal_aarch64::uart_puts(b" (");
    berry_hal_aarch64::uart_puts(sysver::git_ident().as_bytes());
    // 构建元数据（VER §1）：工具链 + profile——行为异常时排除工具链变量。
    berry_hal_aarch64::uart_puts(b" rustc");
    berry_hal_aarch64::uart_puts(option_env!("BERRY_RUSTC_VER").unwrap_or("?").as_bytes());
    if cfg!(debug_assertions) {
        berry_hal_aarch64::uart_puts(b" dbg)\n");
    } else {
        berry_hal_aarch64::uart_puts(b" rel)\n");
    }

    // 2b-0：TTBR1 高半表自校验（RAM 魔数 + GIC PIDR2 双别名，见 HAL `mmu`）。
    // 不过 = 高半翻译未生效，2b-1 重链前必须在此暴露——panic 停机优于带病前进。
    if !berry_hal_aarch64::kva_ok() {
        panic!("KVA alias check failed: TTBR1 high-half not translating");
    }
    berry_hal_aarch64::uart_puts(b"KVA ok\n");

    // 北极星审计修（2026-11-15）：TTBR0 ASID 位域环回探针——MMU 已开、boot
    // 单线程 DAIF 屏蔽窗、先于任何任务地址空间激活（首个 activate_aspace 在
    // 调度器首切）。位域不环回（QEMU HVF 形）⇒ P0-3 免失效激活档整档退化
    // 全量档（按号 TLB 语义不可依托——详见 HAL `mmu::ASID_TLB_UNTRUSTED`）。
    // SAFETY: 上行合同（单线程窗 + MMU 开 + 首激活前）恰为本点位。
    unsafe { berry_hal_aarch64::probe_asid_field_roundtrip() };

    // V-1a：入口首参分流——EFI 路命中即打标记（**EFI 路专属**，smoke 的
    // -kernel 五跑不见此行）；未中 → None，既有 DTB/fw_cfg 路零扰动。
    // 插点在 KVA ok 之后：probe 经高半直映读 handoff 页，别名已自证。
    let handoff = handoff::probe(boot_x0);
    // Only the virt board carries a fw_cfg device. The serial board was
    // identified by the HAL before Rust startup, before RTC/display access.
    let serial_board = berry_hal_aarch64::alt_board();
    if serial_board {
        berry_hal_aarch64::uart_puts(b"board: PL011 GICv3 (no fw_cfg or virtio-mmio)\n");
    }
    // 波一刀 B（状态栏可信化）：宿主壁钟注入消费（fw_cfg `opt/berry/rtc`
    // epoch 秒 → 双 Atomic 锚存 → sys_clock_read(CLOCK_REALTIME)）。
    // EFI/-kernel 两路同点、ktest 之前——ktest 的 clock 负样本（id=2）
    // 不依赖注入态；缺席（-kernel 冒烟拓扑）零行零扰动。
    rtc::boot_init();
    // S-1：EFI 路标记（handoff 后续被 rootfs 装载消费 move 走，先钉存）——
    // smp_bringup 的 conduit 门之一（EFI 路 PSCI 归固件管，S-1 盒子跳过）。
    let efi_boot = handoff.is_some();
    // 开机双模式 v4 携面快照（契约 §4）：handoff 稍后被 rootfs 装载 move 进
    // #69：fdt_paddr 先取走（handoff 下文 move 进 mm::init——同款先例）。
    let keyboard_hint = handoff.filter(|h| h.version == 4).map(|h| h._r4).unwrap_or(0);
    let hoff_fdt_pa: u64 = handoff.filter(|h| h.version >= 4).map(|h| h.fdt_paddr).unwrap_or(0);
    // mm::init，先钉存（`efi_boot`/`gop_saved` 同款先例）。version < 4 的老
    // 交接帧与 -kernel 路整面缺席（`V4Info::ABSENT`：splash、旗全清、hz 0）。
    let v4 = handoff.map(handoff::v4_info).unwrap_or(handoff::V4Info::ABSENT);
    // 装载器五条转录（契约 §6.1）：KERNEL_ENTRY 已打，按锚式回推；loader_ms
    // 全零（老交接帧、读不到频率）五条与入口同刻。位次在 KERNEL_ENTRY 之后。
    bootface::transcribe_loader(&v4.loader_ms, entry_t_ns);
    // 内核是否写过交接来的帧缓冲（ktest 形自画或第 0 帧不在位的整屏清黑）——
    // 交付 fb VMO 前对缓冲段做一次 dcache clean 的门（真机缓存属性过渡钩手）。
    let mut fb_kernel_written = false;
    // 其中「画过条区」（只有 ktest 形自画会置——fbinfo 第 11 域 bit 24；整屏清黑不算）。
    let mut fb_kernel_selfdraw = false;
    // sim-S3（PM-16 §4.4 步3）：PSCI 深睡能力探测——EFI/EL2/TCG/KVM 四路
    // 同点打 `PSCI susp=`（EL1 路前置 `PSCI version 0x…` conduit 活证行）。
    // **必须在 ktest::run 之前**：PWRDEG 断言读缓存；probe 只读 boot EL 静态
    // 量 + 至多两条 HVC，对后续 boot 链零扰动。
    berry_hal_aarch64::psci::probe(efi_boot);
    // GUI-1：GOP 事实五域钉存（V-6a 只打点，GUI-1 起消费——fb VMO 授能块
    // 在 rootfs/virtio 插表段；handoff @下文 move 进 mm::init 前取走，
    // `efi_boot` 同款先例）。
    let mut gop_saved: Option<(u64, u32, u32, u32, u32)> = None;
    // fbinfo 第 6 域编码（刀 6 双模式）：0 = 非 GUI；1 = GUI+splash；
    // 2 = GUI+verbose（guifbd 据此决定自检后清屏与否）。
    // 初值免写：下方 boot splash 块无条件重赋（非 GUI/GUI+splash/GUI+verbose
    // 三态），fbinfo 第 6 域读点在重赋之后——`0` 初值从不被读。
    let mut gui_mode_val: u64;
    let mut native_gop = None;
    // GUI P2：ramfb 手机档成功时置 1——随 fbinfo 第 6 域交 guifbd，
    // GUI 模式 console 只走串口/记账，不上屏盖桌面。
    let mut gui_mode = false;
    // 刀1（刷新率体系规范 §4-2）：@Hz 率域随 fbinfo 第 7 域交 guifbd 软面板
    //（ramfb_set 成功时才落值——几何回退则率域同回退 60；缺省 60）。
    let mut gui_hz: u16 = 60;
    // `gui_hz` 是否来自真值（display 键合法 @Hz / 交接帧 bit3 / ramfb 请求合法 @Hz）；
    // false = 回落 60 默认——boost 帧周期此时改用 form 声明的面板能力（若 >0）。
    let mut gui_hz_truth = false;
    // 融合后的**生效**帧率（boost 窗口与 fbinfo 第 7 域共用）：协商真值 / form 面板能力 /
    // 回落默认三者裁定后的值——guifbd 的合成节拍与内核 boost 帧周期必须同一数，否则
    // 内核按 120 算窗口、guifbd 按 60 出帧。boost 块的门是 `(gui_mode && gui_hz>0) || form_hz>0`
    // ——gui_mode 时必进，所以 gui_mode 下此值必被设；非 gui_mode 下 fbinfo 不写第 7 域。
    let mut gui_hz_eff: u16 = 60;
    // 540×1200 等超出固件 GOP 缓冲的档：boot 先记 pending，mm::init 后从
    // buddy 取连续块、重编程 ramfb；失败回退固件几何（hz 随行——defer 期
    // 率域先记，成败落值在重编程点）。
    let mut pending_mode: Option<(u32, u32, u16)> = None;
    let print_fb = |g: (u64, u32, u32, u32, u32)| {
        berry_hal_aarch64::uart_puts(b"FB ok ");
        berry_hal_aarch64::uart_put_dec(g.1 as u64);
        berry_hal_aarch64::uart_puts(b"x");
        berry_hal_aarch64::uart_put_dec(g.2 as u64);
        berry_hal_aarch64::uart_puts(b" fmt=");
        berry_hal_aarch64::uart_put_dec(g.4 as u64);
        berry_hal_aarch64::uart_puts(b" stride=");
        berry_hal_aarch64::uart_put_dec(g.3 as u64);
        berry_hal_aarch64::uart_puts(b" fb=");
        berry_hal_aarch64::uart_put_hex64(g.0);
        berry_hal_aarch64::uart_puts(b"\n");
        // 开机事件环里程碑 KERNEL_FB：显示几何定局（契约 §6.1——每个 `FB ok`
        // 打点处即定局；三处 print_fb 调用点共用本闭包，零串口行新增）。
        bootface::post(berry_telface::STAGE_KERNEL_FB, 0);
    };
    if let Some(h) = handoff {
        berry_hal_aarch64::uart_puts(b"HANDOFF ok ver=");
        berry_hal_aarch64::uart_put_dec(h.version as u64);
        berry_hal_aarch64::uart_puts(b"\n");
        // P3/V10：boot 期验签槽最小消费（设计 = docs/设备侧验签与账本落盘
        // 设计-v1.0.md §一 boot 期四步步 3 的内核侧打点——「槽已填+验签
        // 结果」链通证明，init_segs 版本分派同族的最小消费面）。判定律
        // 单源 = berry_hofface::v10_gate（W3-Q15 同纪律）：meas_root 非全零
        // ∧ sig_slot off/len 双非零 ∧ 槽区落窗 = BerryBoot 验过填槽（§4.1
        // 决策表第三行）→ 打 VBS 行；全零 = 未度量（第一行 unverified，
        // QEMU 默认无签镜像恒落此行）→ 零行零扰动。深度消费（verified
        // bootstate 四态汇成下游 keystored/盘加密绑定）随 P8。
        if berry_hofface::v10_gate(
            &h.meas_root,
            h.sig_slot_off,
            h.sig_slot_len,
            berry_hal_aarch64::RAM_BASE as u64,
            berry_hal_aarch64::RAM_TOP as u64,
        ) {
            // SAFETY: gate 已验槽区 [off, off+len) 落 [RAM_BASE, RAM_TOP)
            // 且高半直映 L2 全覆盖 RAM 窗（probe 同论证）；boot 单线程、
            // BerryBoot 写完才 br entry，此后只读。前 8B hex = 链通对拍
            // 证据面（槽所指 KERNEL.SIG 首字节），全槽消费随 P8。
            let slot_head = unsafe {
                core::ptr::read_volatile(phys_to_virt(h.sig_slot_off as usize) as *const u64)
            };
            berry_hal_aarch64::uart_puts(b"VBS ok slot=");
            berry_hal_aarch64::uart_put_hex64(h.sig_slot_off);
            berry_hal_aarch64::uart_puts(b" len=");
            berry_hal_aarch64::uart_put_dec(h.sig_slot_len);
            berry_hal_aarch64::uart_puts(b" meas=");
            let head = u64::from_le_bytes(h.meas_root[0..8].try_into().unwrap());
            berry_hal_aarch64::uart_put_hex64(head);
            berry_hal_aarch64::uart_puts(b" sig=");
            berry_hal_aarch64::uart_put_hex64(slot_head);
            berry_hal_aarch64::uart_puts(b"\n");
        }
        // V-6a：GOP 携面消费（BerryBoot banner 期 QueryMode → handoff
        // @56..@76；fbcon 数据源先行到内核——打点即「事实到内核」证据，
        // MMIO 窗授能/fbcon 服务随后刀）。零值 = 无此物：QEMU `-kernel`
        // 路与无显示设备 EFI 路恒缺席，零扰动（EFI 路专属行，同 HANDOFF）。
        // A firmware linear framebuffer needs neither ramfb nor the GUI server.
        if serial_board && v4.boot_face != berry_hofface::BOOT_FACE_HEADLESS {
            native_gop = handoff::gop_info(h);
        }
        if let Some(g) = handoff::gop_info(h).filter(|_| !serial_board) {
            // GUI P2：可选启动模式请求（`-fw_cfg name=opt/berry/display,
            // string=480x1000@60`）。一次性把 ramfb scanout 切到手机档；
            // 不每帧 commit——`berry shell` 直接读 memory-backend-file
            // 的 RAM 镜（宿主共享 RAM 面）。缺席 = 原 800×600 零扰动。
            let (mut gw, mut gh, mut gs) = (g.width, g.height, g.stride);
            let mut need_alloc = false;
            if v4.fb_owned {
                // 开机双模式（契约 §2/§4，`fb_flags.bit1`）：缓冲由 BerryBoot
                // AllocatePages 分配、几何即目标几何、ramfb 已编程到它——内核
                // **不另取块、不重编程**，跳过下面的 DISP 分支逐字节（新
                // BerryBoot 下 `DISP defer`/`ramfb: select=` 两行不再出现，都不是
                // 标记）。率：有 display 键仍以键为准，否则交接帧 fb_hz，否则 60。
                gui_mode = true;
                gui_hz = match display_mode_req() {
                    Some((_, _, hz, truth)) => { gui_hz_truth = truth; hz },
                    // 交接帧 fb_hz：只有 bit3（来自显示键的合法 @Hz）才是面板节拍真值；
                    // 老 BerryBoot 不写 bit3 / 无键回落 60 → 非真值（boost 帧周期改用 form）。
                    None if v4.fb_hz != 0 => { gui_hz_truth = v4.fb_hz_from_key; (v4.fb_hz & 0xFFFF) as u16 },
                    None => 60,
                };
            } else if let Some((w0, h, hz, hz_truth)) = display_mode_req() {
                // ramfb 宽度 32 对齐（2026-11-15 会审定谳）：非对齐宽（如
                // 1080）传 QEMU 后 surface 按对齐几何（1088）建、扫出断裂
                // ——客机画面完整进 ramfb 而 VNC/screendump 恒黑帧；对齐后
                // 1088×1920 全链实证恢复（画面/导航条/输入）。480/800 天生
                // 对齐从未触雷。8px 边缘列由壁纸铺满消化，launcher 按
                // fbinfo 几何自适应零改动。证据：.agents/research/2026-11-15-
                // 1080p恒黑根因会审.md 终审补记。
                let w = (w0 + 31) & !31;
                let stride = w.saturating_mul(4);
                let cap = (g.stride as u64) * (g.height as u64);
                let need = (stride as u64) * (h as u64);
                if w == 0 || h == 0 {
                    berry_hal_aarch64::uart_puts(b"DISP fail\n");
                } else if need <= cap {
                    if berry_hal_aarch64::fwcfg::ramfb_set(g.fb_pa, w, h, stride) {
                        gw = w;
                        gh = h;
                        gs = stride;
                        gui_mode = true;
                        gui_hz = hz;
                        gui_hz_truth = hz_truth;
                        berry_hal_aarch64::uart_puts(b"DISP ok ");
                        berry_hal_aarch64::uart_put_dec(gw as u64);
                        berry_hal_aarch64::uart_puts(b"x");
                        berry_hal_aarch64::uart_put_dec(gh as u64);
                        berry_hal_aarch64::uart_puts(b"@");
                        berry_hal_aarch64::uart_put_dec(hz as u64);
                        berry_hal_aarch64::uart_puts(b"\n");
                    } else {
                        berry_hal_aarch64::uart_puts(b"DISP fail\n");
                    }
                } else {
                    pending_mode = Some((w, h, hz));
                    need_alloc = true;
                    berry_hal_aarch64::uart_puts(b"DISP defer ");
                    berry_hal_aarch64::uart_put_dec(w as u64);
                    berry_hal_aarch64::uart_puts(b"x");
                    berry_hal_aarch64::uart_put_dec(h as u64);
                    berry_hal_aarch64::uart_puts(b"@");
                    berry_hal_aarch64::uart_put_dec(hz as u64);
                    berry_hal_aarch64::uart_puts(b"\n");
                }
            }
            gop_saved = Some((g.fb_pa, gw, gh, gs, g.format));
            if !need_alloc {
                print_fb((g.fb_pa, gw, gh, gs, g.format));
            }
        }
    }

    // 2b-2：低半身份表退役——TTBR0 ← 内核空表 + `tlbi vmalle1is`。此后低半任何
    // 访问必然 fault（ktest ASPACE 用例正向断言）；UART/GIC MMIO 已走高半直映，
    // 内核对低半零依赖。回退开关见 HAL `mmu::RETIRE_IDENTITY`。
    berry_hal_aarch64::retire_low_half();

    // SAFETY: 启动单线程、`rust_main` 入口仅调用一次。V-1b 起 handoff 透传：
    // EFI 路按 memmap reserve（打 MMAP ok 标记），QEMU 路/坏图降级仅保
    // [RAM_BASE, kernel_end)——两侧同为合法 buddy 序（守恒面见 buddy 测试）。
    unsafe { mm::init(handoff, boot_x0) };
    // #69 门控写臂：EFI 路递了 DTB（fdt_paddr != 0）且 DTB 明确无
    // qemu,fw-cfg 节点 → 关门——此后内核侧 fw_cfg 五口零 MMIO 触碰。
    // fdt_paddr == 0（固件没递 DTB）或 DTB 畸形 = 无法判定，不关门
    //（沿旧行为，QEMU 兼容）；`-kernel` 路 handoff 缺席同不关。
    if hoff_fdt_pa != 0 {
        match dtb::boot_slice(hoff_fdt_pa as usize)
            .and_then(|dtb| berry_dtbface::has_fw_cfg(dtb))
        {
            Some(false) => {
                berry_hal_aarch64::fwcfg::dtb_deny();
                berry_hal_aarch64::uart_puts(b"fwcfg: dtb has no fw-cfg node (gate)\n");
            }
            Some(true) => {}
            None => {
                berry_hal_aarch64::uart_puts(b"fwcfg: dtb unreadable (open)\n");
            }
        }
    }
    // Wave 0 W0-8b/W0-8c：启用带 4KiB 硬件守卫页的内核栈分配器与 ChaCha20 CSPRNG。
    kstack::init();
    cprng::init(boot_x0 as u64);
    // 开机事件环里程碑 KERNEL_MM（契约 §6.1：mm::init 后）。
    bootface::post(berry_telface::STAGE_KERNEL_MM, 0);

    // GUI P2：超出 GOP 缓冲的模式（如 540×1200）在 buddy 就绪后取连续块，
    // 重编程 ramfb；失败回退固件几何并补 FB ok（host 只等这一行）。
    if let Some((w, h, hz)) = pending_mode {
        let stride = w.saturating_mul(4);
        let bytes = (stride as u64) * (h as u64);
        let pages = ((bytes + 0xFFF) / 0x1000) as usize;
        let order = pages.next_power_of_two().trailing_zeros() as usize;
        let mut done = false;
        if let Ok(pfn) = mm::frames().alloc_order(order) {
            let pa = (pfn << 12) as u64;
            if berry_hal_aarch64::fwcfg::ramfb_set(pa, w, h, stride) {
                let fmt = gop_saved.map(|g| g.4).unwrap_or(1);
                gop_saved = Some((pa, w, h, stride, fmt));
                gui_mode = true;
                gui_hz = hz;
                gui_hz_truth = true;
                done = true;
                berry_hal_aarch64::uart_puts(b"DISP ok ");
                berry_hal_aarch64::uart_put_dec(w as u64);
                berry_hal_aarch64::uart_puts(b"x");
                berry_hal_aarch64::uart_put_dec(h as u64);
                berry_hal_aarch64::uart_puts(b"@");
                berry_hal_aarch64::uart_put_dec(hz as u64);
                berry_hal_aarch64::uart_puts(b"\n");
                print_fb((pa, w, h, stride, fmt));
            } else {
                let _ = mm::frames().free(pfn, order);
            }
        }
        if !done {
            berry_hal_aarch64::uart_puts(b"DISP fail\n");
            if let Some(g) = gop_saved {
                print_fb(g);
            }
        }
    }

    // boot splash（黑屏止血）：FB ok 后立即持有绘制面——ktest/bench/服务
    // 启动全程进度可视。仅 fmt=1（XRGB8888）。开机双模式（契约 §2/§3）：
    // - 模式真值 = 交接帧 `boot_face`（v4）；老交接帧/-kernel 路回退读 fw_cfg
    //   `opt/berry/bootmode`（QEMU 专用兼容）。verbose 形内核**不进任何绘制**
    //   （不清屏、不画条、不镜像串口字节上屏——滚日志面归用户态 guifbd 跟读
    //   klog 环；2026-11-30 止血：原镜像钩子注册块整段退役，钩子的函数指针
    //   类型错就是 verbose 形 FB ok 后停死的根因）。
    // - 生产形（`noktest` 在席）内核对显示面**零像素**（甲4、甲5 由结构保证）；
    //   ktest 形（`noktest` 缺席）且 splash 模式保留今天的 `splash::init` 加
    //   ktest.rs 八处 `step` 自画，画在交接来的那块缓冲上。
    // - 任何形态第 0 帧不在位（`fb_flags.logo_drawn == 0`：老 BerryBoot、写帧
    //   失败回退、写帧失败回退到 DISP 路的新 buddy 块）整屏清黑一次——固件
    //   文字残影或 buddy 残值不得经 guifbd 首帧 TRANSFER 推上屏（§4.4）。
    {
        let verbose = if handoff.is_some_and(|h| h.version >= 4) {
            v4.boot_face == berry_hofface::BOOT_FACE_VERBOSE
        } else {
            berry_hal_aarch64::fwcfg::find_file("opt/berry/bootmode")
                .map(|e| {
                    let mut buf = [0u8; 16];
                    let n = e.size as usize;
                    if n <= buf.len() && berry_hal_aarch64::fwcfg::read_to(&e, &mut buf[..n]) {
                        &buf[..n] == b"verbose"
                    } else {
                        false
                    }
                })
                .unwrap_or(false)
        };
        // 生产形默认：EFI 镜像启动即生产形态（不再依赖私有 fw_cfg 键）；测试形态由
        // `opt/berry/ktest` 显式强制（见下方 PROD_FORM 段同律）。
        let ktest_forced_here = berry_hal_aarch64::fwcfg::find_file(KTEST_PROBE_NAME).is_some();
        let prod_form_here = !ktest_forced_here
            && (efi_boot
                || serial_board
                || berry_hal_aarch64::fwcfg::find_file(NOKTEST_PROBE_NAME).is_some());
        // 非 splash 模式（verbose / headless）内核一律不画；splash 模式只有
        // ktest 形自画。
        let kernel_selfdraw = !prod_form_here && !verbose && v4.boot_face == berry_hofface::BOOT_FACE_SPLASH;
        if gui_mode {
            if let Some((fb_pa, w, h, stride, fmt)) = gop_saved {
                if fmt == 1 {
                    let fb_va = phys_to_virt(fb_pa as usize);
                    if kernel_selfdraw {
                        splash::init(fb_va, w, h, stride);
                        fb_kernel_written = true;
                        fb_kernel_selfdraw = true;
                    } else if !v4.logo_drawn {
                        // 第 0 帧不在位：一个 memset，不画 logo 不画条。
                        splash::clear(fb_va, w, h, stride);
                        fb_kernel_written = true;
                    }
                }
            }
        }
        // fbinfo 第 6 域编码：0 = 非 GUI；1 = GUI+splash；2 = GUI+verbose
        // （headless 归 GUI 加 splash——内核零像素由第 10 域原值交 guifbd）。
        gui_mode_val = if gui_mode {
            if verbose {
                splash::FBINFO_GUI_VERBOSE
            } else {
                splash::FBINFO_GUI_SPLASH
            }
        } else {
            0
        };
    }

    // G-eco 入机侧第一刀：rootfs（initrd 角色）装载，三源按序——
    // ①（V-1c/A1-3b）handoff init：BerryBoot 从盘读 INITRD.BIN 页钉后经
    //    handoff 递送（fw_cfg 的 EFI 路替代者——EFI 固件面无 fw_cfg 具名
    //    文件机制）。**按 version 分派**（A1-3b §3.2.1）：v1 = 分段描述符
    //    数组（ BerryBoot 8MiB 目标段逐段 AllocatePages——40MB+ blob 的
    //    递送形态，绕开固件大连续段地形墙）：单段零拷贝借片、多段 VMO
    //    逐页拼装（源切片直传，堆零暂存）；v0 = init_blob_*（@80/@88）
    //    单 blob 原路（旧装载器照跑）。零段/坏值降级不死（boot 期无
    //    panic 纪律）；
    // ② 入口 x0 的 DTB `/chosen` initrd 物理区间 → 高半直映拷出（真机/
    //    Linux boot 协议路径；QEMU 非 Linux ELF 直加载实测 x0=0、RAM 无
    //    DTB、`-initrd` 整体不加载——initrd/dtb/cmdline 机制全在 QEMU
    //    hw/arm/boot.c 的 is_linux 分支，2026-10 实证）；**V-1a 起 handoff
    //    命中时本源按缺席处理**（x0 是 handoff PA 非 DTB）；
    // ③ QEMU fw_cfg 具名文件（目录自描述名字+大小、无魔法地址）。A1-3b 起
    //    双形态：**多卷优先**（`opt/berry/rootfs0..N` 连续前缀，mkcpio
    //    `--split` 产链对口——40MB+ blob 的递送形态）→ boot 期 VMO 逐页
    //    拼装（堆峰 = 单 chunk）；rootfs0 缺席回落**旧名单**
    //    `opt/berry/rootfs` 单卷整读（原路零漂移；两名并在 = rootfs0 优先，
    //    多卷是权威形态旧名忽略）。
    // 装进 boot 期缓冲，下一步包只读 VMO 交 svcmgr（cpio/ELF 解析全在
    // 用户态——微内核只补「字节流变对象」原语）。无 rootfs = 正常降级
    // （不带 -fw_cfg 的既有 run/smoke 零扰动）。
    let rootfs: Option<(&[u8], RootfsBuf)> = handoff
        .and_then(|h| {
            if h.version >= 1 {
                // v1：分段数组是唯一 init 事实源（init_blob_* 置零不读）。
                // 结构校验（同页自相对/对齐/界检）在 `handoff::init_segs`；
                // 空段（无 INITRD/违约）→ None 回落下一源。失败路打
                // `rootfs: <成因>` 诊断行（只此几处、恒在 `ROOTFS absent`
                // 前一行——机器可读缺席报告，canon 成功路零输出）。
                let segs: &[handoff::InitSeg] = match handoff::init_segs(h, boot_x0) {
                    Some(s) => s,
                    None => {
                        berry_hal_aarch64::uart_puts(b"rootfs: isegs=rej\n");
                        &[]
                    }
                };
                if segs.is_empty() {
                    berry_hal_aarch64::uart_puts(b"rootfs: isegs=0\n");
                    return None;
                }
                // Σ 总量帽（与 fw_cfg 多卷路同口径——A1-1 帽分家执法点）；
                // 判定律单源 `berry_rootface::segs_total_step`（W3-Q85）。
                let mut total: usize = 0;
                for s in segs {
                    total = match berry_rootface::segs_total_step(total, s.len as usize) {
                        Some(t) => t,
                        None => {
                            berry_hal_aarch64::uart_puts(b"rootfs: isegs=cap\n");
                            return None;
                        }
                    };
                }
                if segs.len() == 1 {
                    // 单段零拷贝借片：与 v0 同纪律（源已在 DRAM，EfiLoaderData
                    // 保留区即归宿——RootfsBuf 头注）。
                    let (pa, len) = (segs[0].pa as usize, segs[0].len as usize);
                    // SAFETY: init_segs 已界检整段在 [RAM_BASE, RAM_TOP)——
                    // 高半直映 L2 全覆盖，from_raw_parts 必落已映射块。
                    let p = phys_to_virt(pa) as *const u8;
                    let bytes: &'static [u8] =
                        unsafe { core::slice::from_raw_parts(p, len) };
                    Some((b"handoff" as &[u8], RootfsBuf::Borrowed(bytes)))
                } else {
                    // 多段 VMO 逐页拼装（A1-3b 终段：**逐段增量
                    // commit→copy→即回收**）：源切片直传 `Vmo::write`（源
                    // 已在 DRAM 高半别名——堆零暂存，比 fw_cfg 路 4MiB
                    // chunk 更低调堆峰）；页模型与 fw_cfg 多卷路同形（commit
                    // 逐页出帧、物理不连续无碍）。commit 不整刀 upfront——
                    // 一次性 `commit(0, total)` 令段页 + VMO 页**瞬态双份**
                    // （44.4MiB blob 首验实踩：MMAP 保留 21861 页 → 空闲
                    // ~10907 < commit 需求 11367 → NoFrames → ROOTFS absent；
                    // 次段「双份 80MiB/128MiB 结构性不可行」的瞬态版，常驻
                    // 版已被段页回收治、瞬态版在此治）；逐段化后峰值 = 已
                    // 提交 VMO + 当前段宽，已拷段页即时回 buddy 供后续段
                    // commit 复用。前置条件：BerryBoot 分段器 8MiB 折半 +
                    // AllocatePages 页粒度 → 内段恒页倍数（末段任意——commit
                    // 页取整覆盖，VMO 容量 = ceil(total/4096) 恰容纳；内段
                    // 若违约非页倍 → commit -Unaligned loud absent，非静默）。
                    let mut vmo = match vmo::Vmo::create(total) {
                        Ok(v) => v,
                        Err(_) => {
                            berry_hal_aarch64::uart_puts(b"rootfs: vmo=create\n");
                            return None;
                        }
                    };
                    let mut off: usize = 0;
                    for s in segs {
                        let len = s.len as usize;
                        let plen = len.div_ceil(PAGE_SIZE) * PAGE_SIZE;
                        if vmo.commit(mm::frames(), off, plen).is_err() {
                            berry_hal_aarch64::uart_puts(b"rootfs: vmo=commit\n");
                            return None;
                        }
                        // SAFETY: 同上——init_segs 已逐段界检。
                        let src = unsafe {
                            core::slice::from_raw_parts(
                                phys_to_virt(s.pa as usize) as *const u8,
                                len,
                            )
                        };
                        if vmo.write(off, src).is_err() {
                            berry_hal_aarch64::uart_puts(b"rootfs: vmo=write\n");
                            return None;
                        }
                        // 段页即时回收（A1-3b）：本段内容已全量进 VMO——
                        // EfiLoaderData 段页按段区间归还 buddy（AllocatePages
                        // 页粒度 == ceil(len/4096)，回收恰无漏无溢）。单段
                        // Borrowed 不回收（段即活 rootfs 本体）；fw_cfg 路
                        // chunk 缓冲逐卷复用无此面。
                        mm::frames().release(s.pa as usize, len);
                        off += len;
                    }
                    // 对账（拼装完整性——同 fw_cfg 路纪律；谓词单源
                    // `berry_rootface::assembly_matches`，W3-Q85）。
                    if !berry_rootface::assembly_matches(off, total) {
                        berry_hal_aarch64::uart_puts(b"rootfs: vmo=off\n");
                        return None;
                    }
                    Some((b"handoff" as &[u8], RootfsBuf::Assembled(vmo, total)))
                }
            } else {
                // v0：init_blob_* 单 blob 原路（旧装载器兼容面）。域门判定律
                // 单源 `berry_rootface::blob_span_ok`（W3-Q85：零拒/帽拒/
                // 窗下界/回卷四查判序 host 钉板）。
                let (pa, len) = (h.init_blob_pa, h.init_blob_len);
                if !berry_rootface::blob_span_ok(
                    pa,
                    len,
                    berry_hal_aarch64::RAM_BASE as u64,
                    berry_hal_aarch64::RAM_TOP as u64,
                ) {
                    return None;
                }
                // SAFETY: 界检已过（整段在 DRAM 窗内）——高半直映 L2 全覆盖，
                // from_raw_parts 读取必落在已映射块内（与 dtb 路同款论证）。
                let p = phys_to_virt(pa as usize) as *const u8;
                // 'static：DRAM 直映视图，寿命 = 整机；blob 留 EfiLoaderData
                // 保留区即其归宿（零拷贝直用——RootfsBuf 头注）。
                let bytes: &'static [u8] =
                    unsafe { core::slice::from_raw_parts(p, len as usize) };
                Some((b"handoff" as &[u8], RootfsBuf::Borrowed(bytes)))
            }
        })
        .or_else(|| {
            if handoff.is_none() {
                dtb::boot_probe(boot_x0)
                    .map(|(s, e)| {
                        // SAFETY: boot_probe 已界检区间在 [RAM_BASE, RAM_TOP)——高半
                        // 直映 L2 全覆盖，from_raw_parts 读取必落在已映射块内。
                        let pa = phys_to_virt(s as usize) as *const u8;
                        // 'static 同 handoff 路：boot 保留区直映视图，零拷贝。
                        let bytes: &'static [u8] =
                            unsafe { core::slice::from_raw_parts(pa, (e - s) as usize) };
                        (b"dtb" as &[u8], RootfsBuf::Borrowed(bytes))
                    })
            } else {
                None // EFI 路：x0 非 DTB——dtb 源缺席（fw_cfg 链照常兜底）
            }
        })
    .or_else(|| {
            use berry_hal_aarch64::fwcfg;
            // A1-3b：多卷优先——rootfs0 在位即走拼装路（发现/帽检/拼装全在
            // `fwcfg_rootfs_multivol`，bytes= 打点走 RootfsBuf::len 同源）。
            if let Some(buf) = fwcfg_rootfs_multivol() {
                return Some((b"fwcfg" as &[u8], buf));
            }
            let entry = fwcfg::find_file(fwcfg::ROOTFS_NAME)?;
            let size = entry.size as usize;
            // no-panic：与 vmo_create 32MiB 同口径——巨 blob 分配 abort 是
            // boot 期可触发 panic，超限/空文件一律降级为「无 rootfs」存活。
            // 域门单源 `berry_rootface::vol_admit(size, 0)`（空卷拒/单卷帽
            // 两判与多卷发现门同律；Σ=0 无溢出/总量帽面——W3-Q85）。
            if !matches!(
                berry_rootface::vol_admit(size, 0),
                berry_rootface::VolOutcome::Admit(_)
            ) {
                return None;
            }
            let mut buf = alloc::vec![0u8; size];
            if !fwcfg::read_to(&entry, &mut buf) {
                return None;
            }
            Some((b"fwcfg" as &[u8], RootfsBuf::Owned(buf)))
        });
    // G5 内核半（§1.6-补）：boot-params 扫描在 rootfs 入静态槽**之前**
    //（借本地 buf；通道裁决 + 消费契约 = bootparams.rs 头注）。件缺 =
    // None 静默（空 params 不投放的工具侧合同——默认镜像零行）。
    // Only an explicit Shell rootfs stamp opts into a direct interactive boot.
    // A damaged full image missing GUI files must not be silently reclassified.
    let shell_image = rootfs.as_ref().is_some_and(|(_, buf)| {
        use bootparams::ByteSource;
        let src = buf.params_src();
        let Some((off, 6)) = bootparams::find(&src, b"etc/berry-variant") else { return false; };
        let mut label = [0; 6];
        src.read_at(off, &mut label) && &label == b"shell\n"
    });
    if shell_image {
        if serial_board && v4.boot_face != berry_hofface::BOOT_FACE_HEADLESS {
            usb_console::publish(keyboard_hint);
        }
        SHELL_IMAGE.store(true, core::sync::atomic::Ordering::Relaxed);
        berry_hal_aarch64::uart_puts(b"boot variant=shell\n");
    }
    let desktop_root = serial_board && !shell_image && rootfs.as_ref().is_some_and(|(_, buf)| {
        let src = buf.params_src();
        bootparams::find(&src, b"etc/berry-variant").is_none()
            && [b"bin/guifbd" as &[u8], b"bin/gui-wmd", b"bin/berry-launcher"]
            .iter().all(|path| bootparams::find(&src, path).is_some())
    });
    let boot_params = rootfs
        .as_ref()
        .and_then(|(_, buf)| bootparams::scan(&buf.params_src()));
    match rootfs {
        Some((src, buf)) => {
            let bytes = buf.len();
            // SAFETY: boot 单线程写入、此后只读；消费点随下一步「包只读
            // VMO 交 svcmgr」——不进任何并发路径。
            unsafe { *(&raw mut ROOTFS) = Some(buf) };
            berry_hal_aarch64::uart_puts(b"ROOTFS ok src=");
            berry_hal_aarch64::uart_puts(src);
            berry_hal_aarch64::uart_puts(b" bytes=");
            berry_hal_aarch64::uart_put_dec(bytes as u64);
            berry_hal_aarch64::uart_puts(b" vols=");
            // SAFETY: boot 单线程写入后只读（与 ROOTFS 槽同窗口）。
            berry_hal_aarch64::uart_put_dec(unsafe { *(&raw const ROOTFS_VOLS_LOADED) } as u64);
            berry_hal_aarch64::uart_puts(b"\n");
            // 开机事件环里程碑 KERNEL_ROOTFS（契约 §6.1：`ROOTFS ok`；arg = 装配字节）。
            bootface::post(berry_telface::STAGE_KERNEL_ROOTFS, bytes as u32);
            // G5：应用 + eco 行紧随 ROOTFS ok 行（注入点时序约束见
            // bootparams::apply_and_report 头注——timer::init :737 与首
            // spawn :789 均在本点之后，成立）。
            if let Some(o) = &boot_params {
                bootparams::apply_and_report(o);
            }
        }
        None => berry_hal_aarch64::uart_puts(b"ROOTFS absent\n"),
    }

    // Select exactly one writer after the rootfs variant and GUI policy are known.
    // The EFI aperture is a device, not RAM: no fw_cfg, cache clean or splash memset.
    let mut native_desktop = false;
    if let Some(g) = native_gop {
        if desktop_root && !bootparams::gui_off() && linear_console::usable(&g) && g.format == 1 {
            gop_saved = Some((g.fb_pa, g.width, g.height, g.stride, g.format));
            gui_mode_val = splash::FBINFO_GUI_SPLASH;
            native_desktop = true;
            berry_hal_aarch64::uart_puts(b"desktop: linear GOP\n");
        } else {
            linear_console::configure(g);
        }
    }

    // 同一次读取获得频率和 CPU 模型。释放原始字节后才跑 ktest，不跨阶段持有设备树。
    let (platform, dtb_freq) = if efi_boot { (None, None) } else {
        let owned = dtb::fwcfg_slice();
        let tree = owned.as_deref().or_else(|| dtb::boot_slice(boot_x0));
        // 刀 3-4：DT 到手——/psci 说 smc（真板 ATF@EL3、内核 EL2）就切 conduit 并重探；QEMU 说 hvc/无节点 → 不动。
        if let Some(t) = tree {
            let want_smc = berry_dtbface::psci_method_is_smc(t) == Some(true);
            if berry_hal_aarch64::psci::reprobe_with_smc(want_smc, efi_boot) {
                berry_hal_aarch64::uart_puts(b"PSCI conduit=smc (dt) reprobed\n");
            }
        }
        let tree = owned.as_deref().or_else(|| dtb::boot_slice(boot_x0));
        (tree.and_then(platform_cpu::Platform::parse),
         tree.and_then(|d| dtb::root_child_prop(d, b"timer", b"clock-frequency")))
    };
    // Wave 2BZ：bootparams `sched_slice_hz` 缺席 → tierface 平台分级缺省
    //（DTB `/cpus` 早读 → `SchedPolicy.slice_hz`）。**显式覆盖优先**：
    // `Outcome.slice_hz` 在位时跳过本臂。注入点在 `timer::init` 之前
    //（`set_slice_hz` 契约：boot 单线程、init 前写）；零行零扰动。
    if boot_params.as_ref().map_or(true, |o| o.slice_hz.is_none()) {
        if let Some(hz) = platform.as_ref().map(platform_cpu::Platform::slice_hz) {
            if hz > 0 {
                // SAFETY: boot 单线程、timer::init 之前（set_slice_hz 契约）。
                unsafe { berry_hal_aarch64::timer::set_slice_hz(hz as u64) };
            }
        }
    }

    // hal 频率契约：取频只有一个出口（`timer::cntfrq`）。boot 一开头就解析并缓存——vDSO
    // 频率快照、ktest 的时间类样本与 bench 都在 `timer::init` 之前取频；零频或合理域之外
    // 的频率在这里就报错停机，不返回。DTB `/timer` 的 `clock-frequency` 是寄存器读零时的
    // 补值；设备树两条递送通道——fw_cfg 具名文件（QEMU 路，`-kernel` ELF 的 x0 恒 0）在席
    // 优先，否则入口 x0。EFI 路的 x0 是交接帧而非 DTB、也没有 fw_cfg 具名文件，按节点
    // 缺席（`None`）。
    // 探针靴（fw_cfg 键 `opt/berry/zerofreq` 在席）：模拟固件没写 CNTFRQ_EL0 的机型。
    // 没有补值时先把定时器置成「已使能、未屏蔽」的远截止臂——停机行里的 `ctl=11`
    // 于是只可能来自取频致命臂自己的 `mask()`；有补值时是整靴照常走的补值靴，不预置。
    if berry_hal_aarch64::fwcfg::find_file("opt/berry/zerofreq").is_some() {
        if dtb_freq.is_none() {
            // SAFETY: 写 CNTV 系统寄存器；EL1、boot 单线程 DAIF 屏蔽窗（arm_at 契约）。
            // 远截止：当拍不到期，只定型控制位。
            unsafe { berry_hal_aarch64::timer::arm_at(u64::MAX) };
        }
        // SAFETY: boot 单线程 DAIF 屏蔽窗、resolve_freq 之前（inject_zero_freq 契约）。
        unsafe { berry_hal_aarch64::timer::inject_zero_freq() };
        berry_hal_aarch64::uart_puts(b"zerofreq gate on\n");
    }
    // SAFETY: 写模块静态（致命臂另写 CNTV_CTL 并停机）；EL1、boot 单线程。
    unsafe { berry_hal_aarch64::timer::resolve_freq(dtb_freq) };

    // 3-1：注册真 syscall 语义 handler（handle 三操作 + clock_read）进 HAL 表。
    // 必须先于 ktest::run（SYSCALL 用例）与一切用户进程。
    syscall::install();
    // W3-Q104（03 号分派审计机会五 5b）：SYSCALLS 派发表固化只读——install
    // 填毕（本行之上 = 全系统唯一写点）即冻结，此后写表 = D-abort 权限错
    // fatal。窗位硬约束：ktest 之前（探针在 test_syscall 内正向断言）+
    // smp_bringup/arm_slice/enable_irq 之前（boot 单线程 DAIF 屏蔽窗——
    // freeze_syscalls_table 的 # Safety 合同）。
    // SAFETY: boot 单线程 DAIF 屏蔽窗；只动 boot 页表项与完成标记。
    unsafe { berry_hal_aarch64::freeze_syscalls_table() };

    // W3-Q106：vDSO 数据页成像——必须先于 ktest::run（SYSCALL 用例直调
    // NR_PROCESS_CREATE → sys_process_create 装配 AS）与一切用户 AS 装配；
    // 频率快照取自 `timer::cntfrq`（全系统唯一的取频口，上方 boot 块已解析），
    // 无 timer::init 依赖，故可与 syscall::install 同窗（原置 timer::init 后 =
    // boot 序破约，smoke 实跑 PANIC 定谳）。
    vdso::init();

    //（S-2a E0 历史注：sched 舞蹈锁原语槽 set_klock_ops 在下方 park 块前
    // 安装；同批的「①位 置/清器 KLOCK_FLAG 槽」已随 S-4 判例 klock_enter
    // 改道全谱 SVC 窗退役——位面收编 svc_window，见 kern_lock.rs klock_enter 注。）
    // S-3c c-2c slice 2b（3-1b 翻终态正序）：SVC 入口**结构锁窗**槽——HAL
    // 侧结构先行、KL 类内末取/先放（终态全局序 KL 最内，七层冻结序
    // SQ>队列>REAPQ>表），结构位集（SQ→RQ0→
    // RQ1→REAPQ 升序）物理预取 + held 记账 + svc_mask 声明经此回调；handler
    // 内层窗由此全退化。CURRENT 空（ktest/boot）跳过 = ktest 期 SVC 形态
    // 不变（KL 由 HAL 直取恒配平）。fault 面（trap.rs svc_enter 全量形）
    // 同槽同构。
    berry_hal_aarch64::kern_lock::set_svc_window_hook(berry_sched::svc_window);
    // 跨 crate 位对齐编译期执法：HAL 类常量位值 ≡ sched HELD_* 组合——ALL
    // 钉并集 + 中间三档逐档钉组合（保并集的位重排同样编译失败，防 HAL KL
    // 门与 sched 结构锁取放对同一 bit 语义分叉）。
    const _: () = assert!(
        berry_hal_aarch64::kern_lock::SVC_CLASS_ALL
            == (berry_sched::task::HELD_SQ
                | berry_sched::task::HELD_RQ0
                | berry_sched::task::HELD_RQ1
                | berry_sched::task::HELD_REAPQ
                | berry_sched::task::HELD_TABLE)
    );
    const _: () = assert!(
        berry_hal_aarch64::kern_lock::SVC_CLASS_TABLE == berry_sched::task::HELD_TABLE
    );
    const _: () = assert!(
        berry_hal_aarch64::kern_lock::SVC_CLASS_RQ_TABLE
            == (berry_sched::task::HELD_RQ0
                | berry_sched::task::HELD_RQ1
                | berry_sched::task::HELD_TABLE)
    );
    const _: () = assert!(
        berry_hal_aarch64::kern_lock::SVC_CLASS_SQ_RQ_TABLE
            == (berry_sched::task::HELD_SQ
                | berry_sched::task::HELD_RQ0
                | berry_sched::task::HELD_RQ1
                | berry_sched::task::HELD_TABLE)
    );
    // S-3c slice 3-1a：无表档首类（0x37 降档）——同法逐位钉（表位缺席
    // 同样编译失败，防位集漂移）。
    const _: () = assert!(
        berry_hal_aarch64::kern_lock::SVC_CLASS_SQ_RQ
            == (berry_sched::task::HELD_SQ
                | berry_sched::task::HELD_RQ0
                | berry_sched::task::HELD_RQ1)
    );
    berry_sched::set_klock_ops(berry_sched::KlockOps {
        kern_acquire: berry_hal_aarch64::kern_lock::kern_acquire,
        kern_release: berry_hal_aarch64::kern_lock::kern_release,
        print_lock: berry_hal_aarch64::kern_lock::print_lock,
        print_unlock: berry_hal_aarch64::kern_lock::print_unlock,
    });

    // ---- AM-2b（候选①·裁决①）：系统压力 Event + 窗口聚合接线。先于
    // ktest::run（AM2B-K 直调 fold 与真 SVC 清位）与 dpg 计值点
    //（sched::init/dpg::init 均在后）。Event 落内核 bootstrap 表（EL1
    // tag=0 面——ktest svc6 真派发经此表解析）；ObjRef retain ×2：一枚 =
    // 内核静态钉住（fold 出口写位，RX_EV 同款 :845-846 锚——永不
    // release），一枚 = 待移交 svcmgr 表的 dup 令牌（boot fb 段 insert_ref
    // 接管，handle.rs「调用方移交的引用令牌」契约）。窗口长 70ms 按
    // CNTFRQ 换算周期数（裁决②——TCG 频偏，禁编译期常量）。----
    let h_am2b = syscall::bootstrap_table()
        .insert(
            handle::KernelObj::Event(crate::event::Event::new()),
            handle::RIGHT_SIGNAL,
        )
        .expect("main: AM-2b 压力 Event 进 bootstrap 表");
    let p_am2b = syscall::bootstrap_table()
        .get_raw(h_am2b, handle::ObjType::Event, 0)
        .expect("main: 取 AM-2b 压力 Event ObjRef")
        .0;
    // SAFETY: boot 单线程；刚 insert + get_raw 过（在表、类型 Event）——
    // retain ×2（静态钉住 + svcmgr dup 令牌）；静态槽写先于一切读者
    //（RX_EV_H 口径）。handle 本体不留静态槽：ktest 期 WAKEP 清场会 drain
    // bootstrap 表作废槽位（实踩），SVC 清位面改 ktest 现插现关
    //（`am2b_pressure_ktest_handle`）。
    unsafe {
        (*p_am2b.as_ptr()).retain();
        (*p_am2b.as_ptr()).retain();
        *core::ptr::addr_of_mut!(PRESSURE_EV_REF) = Some(p_am2b);
    }
    crate::telemetry::dpg_win_init(
        AM2B_WIN_MS,
        berry_hal_aarch64::timer::cntfrq(),
        berry_hal_aarch64::timer::cntvct(),
        pressure_partial_cross,
    );

    // 取指一致性取证开关：fw_cfg 具名键 `opt/berry/noicsync` 在席即关掉用户页的 PoU 指令缓存同步（vmar.rs `icache_sync_page` 头注）——只给「同一份二进制、只去掉修复」的突变体对照用；关早于 ktest 与首个用户页装入，门控自证行。只在 ktest 靴（`opt/berry/noktest` 缺席）认这个键：它关掉的是正确性修复，生产靴带了键也照常同步并打一行指路。
    // 生产形默认：EFI 镜像（发布盘 / Android VM 挂盘）不需要任何私有 fw_cfg 键即进
    // 生产形态；`opt/berry/ktest` 在位 = 强制测试形态（自检/bench/演示舰队，smoke 用）。
    let ktest_forced = berry_hal_aarch64::fwcfg::find_file(KTEST_PROBE_NAME).is_some();
    let noktest_present = !ktest_forced
        && (efi_boot
            || serial_board
            || shell_image
            || berry_hal_aarch64::fwcfg::find_file(NOKTEST_PROBE_NAME).is_some());
    PROD_FORM.store(noktest_present, core::sync::atomic::Ordering::Relaxed);
    // 生产形态缺省调度片：10Hz（100ms）编译期缺省只留给测试/裸核路径；生产默认
    // 100Hz（10ms，与手机产品配方一致）。显式 bootparams `sched_slice_hz` 优先；
    // DTB 平台分级缺省仅测试形使用（产品显式键覆盖，EFI 路无 DTB）。
    if noktest_present
        && boot_params.as_ref().map_or(true, |o| o.slice_hz.is_none())
    {
        // SAFETY: boot 单线程、timer::init 之前（set_slice_hz 契约）。
        unsafe { berry_hal_aarch64::timer::set_slice_hz(PROD_DEFAULT_SLICE_HZ) };
    }
    if berry_hal_aarch64::fwcfg::find_file(NOICSYNC_GATE_NAME).is_some() {
        if noktest_present {
            berry_hal_aarch64::uart_puts(b"noicsync gate ignored: production form keeps icache sync\n");
        } else {
            vmar::set_icache_sync_off(true);
            berry_hal_aarch64::uart_puts(b"noicsync gate on\n");
        }
    }
    // 用户缓冲预缺页取证开关：fw_cfg 具名键 `opt/berry/noprefault`（prefault.rs 头注）——只给「同一份
    // 二进制、只去掉修复」的突变体对照用；值的长短选形（1 字节全关、2 字节只供读方向、3 字节只供写方向）。
    // 只在 ktest 靴认：生产靴带了键打一行指路并照常预缺页。门控自证行。
    if let Some(e) = berry_hal_aarch64::fwcfg::find_file(PREFAULT_GATE_NAME) {
        if noktest_present {
            berry_hal_aarch64::uart_puts(b"noprefault gate ignored: production form keeps prefault\n");
        } else {
            let (g, mode) = match e.size {
                2 => (2u8, b"ro only\n"),
                3 => (3u8, b"wo only\n"),
                _ => (1u8, b"all off\n"),
            };
            prefault::set_gate(g);
            berry_hal_aarch64::uart_puts(b"noprefault gate on: ");
            berry_hal_aarch64::uart_puts(mode);
        }
    }

    // P0-4（路线图-v1.1）：生产模式跳过开发工具 ktest/bench——fw_cfg 具名键
    // `opt/berry/noktest` 在位才跳过（rt/rwake 门控同款「机制不是自律」，
    // 极性反转：缺席 = 默认全跑，smoke/boot 相逐行零漂移；EFI 路无 fw_cfg
    // 具名文件 = 天然缺席）。ktest/bench 相互独立（bench 只借此处「timer/
    // sched init 前干净窗」的时序位置，无数据依赖；AM-2b 接线在本块之前
    // 不受影响）→ 合并一门跳过，生产 boot 减秒级。
    // 卡住看得见（stuck 面，2026-11-27）：fw_cfg 具名键 `opt/berry/nostuck` 在席
    // 即关（zerofreq/pilat 同款「具名键在位才动」口径；缺席 = 开，默认靴零
    // 扰动——面本身只在有高龄等待者或全系统静默时出行）。关早于首个 tick。
    if berry_hal_aarch64::fwcfg::find_file(NOSTUCK_GATE_NAME).is_some() {
        berry_sched::stuck_set_enabled(false);
        // 门控自证行（noicsync gate on 同款）：行在即键生效——靴自己能分辨键生效还是被忽略。
        berry_hal_aarch64::uart_puts(b"nostuck gate on\n");
    }
    // 主核容量按 MIDR 推（K2 刀 d）——**在 ktest::run 之前**：ktest 开头显式钉回 1024 对称
    // （四组按假 1024 写的测试不翻），`test_midr_capacity` 再按 MIDR 重设验真路径——刀 d
    // 此前跑在 ktest 之后，"1/4/32 全过"实为"没进 ktest"。`install` 的 `p.caps` 若在则后覆盖。
    // 副核在 `secondary_ready` 自己设（MIDR 是 per-core 寄存器）。
    // 主核容量按 MIDR 推（K2 刀 d）——在 DT/firmware 容量之前：`install` 的 `p.caps` 若在则覆盖
    // （更权威）。副核在 `secondary_ready` 自己设（MIDR 是 per-core 寄存器）。对称 QEMU 全 A72 →
    // 全 750 → `min==max` 仍对称；big.LITTLE（A53+A72）→ 431/750 真异构。
    {
        let m = berry_hal_aarch64::smp::midr();
        let cap = berry_hal_aarch64::smp::capacity_for_midr(m);
        berry_hal_aarch64::smp::set_cpu_capacity(0, cap);
        berry_hal_aarch64::uart_puts(b"CPU0 midr=");
        berry_hal_aarch64::uart_put_hex64(m);
        berry_hal_aarch64::uart_puts(b" cap=");
        berry_hal_aarch64::uart_put_dec(cap as u64);
        berry_hal_aarch64::uart_puts(b"\n");
    }
    if !noktest_present {
        ktest::run(efi_boot);

        // B-0（基准与压力测试设计 §4）：内核微基准 + churn 泄漏金丝雀——ktest 后、
        // timer/sched init 前的干净窗口（单线程 IRQ 屏蔽零调度噪声）。门内每次
        // boot 都跑：金丝雀属「主干永远绿」红线，BENCH 行供 smoke/bench.py 收割。
        bench::run();
    }
    // TLBS 模板立即数钉每靴必过（此前只在带 `opt/berry/tlbs` 键的双核靴里走到——那条路
    // 不进任何 CI lane）：取出模板即对拍模板里写死 VA 的四个字与按 `TLBS_DATA_VA` 现算
    // 的编码，模板与常量单改一侧，任何靴（含 noktest 靴）在单线程屏蔽窗里当场 panic。
    // 与 `task_tlbs` 处是同一个无副作用的取模板口。
    assert!(!crate::user::user_tlbc_code().is_empty());

    // 06 号修窗件 1（idle 满核主根因闭合）：演示面 fw_cfg 门——`opt/berry/
    // demo-face` absent/"on" = 演示面在（现状零漂移；EFI 无键路径天然缺席 =
    // 全演示）；"off"/"clean" = task_a/task_b 忙环 + boot EL0 演示舰队 +
    // 其验收 watchdog 不出（runqueue 清空 → idle_loop tickless park → wfi，
    // QEMU vCPU 真睡——06 号 §4-1 修窗预期 idle CPU → ~0%）。极性同
    // noktest「机制不是自律」；值面 fail-open（畸形值一律按 on——注入错
    // 不静默砍演示面，display 畸形降级 None 同族）。
    let demo_face = demo_face_on();
    if !demo_face {
        // storm 门族惯例（LATSGI gate on 同款）：行在 ⟺ 门态可 grep 判别；
        // on/缺席侧零行 = boot 相逐行零漂移。
        berry_hal_aarch64::uart_puts(b"DEMO gate off\n");
    }

    // 调度域遗漏审计 S27 的消费者侧守卫门——fw_cfg 具名键 `opt/berry/itwait`
    // 在位 = svcmgr 在开机批的 intent 回读之前先等子线程 TERMINATED（门值经
    // x1 env 旗标 bit3 递 svcmgr，见下方 `spawn_user_env` 的实参；SPAWN RPC 形
    // 不吃门）。缺席 = 现状零漂移。行名取 `ITW`，与 svcmgr 批尾的 `ITW ok n=`
    // 同头；带 `WAIT ok` 字样的名字撞 tools/markers.sh 的 canon 互非子串门槛。
    let it_wait = berry_hal_aarch64::fwcfg::find_file(IT_WAIT_PROBE_NAME).is_some();
    if it_wait {
        // storm 门族惯例：行在 ⟺ 门态可 grep 判别；缺席侧零行。
        berry_hal_aarch64::uart_puts(b"ITW gate on\n");
    }

    // CP-06（docs/调度彻底计划-v1.2.md §4.1·首份 A/B 数据面）：loadgen 配置
    // 早读——须在 timer::init 前（set_slice_hz 契约：boot 单线程、init 前写、
    // init 消费换算 SLICE）。值语法 `s=<ns>;b=<0|1>`（**分号**分隔——QEMU -fw_cfg 的 string 值以逗号切参；s = timer slack 纳秒
    // 〔0=off〕；b = intent→band 分派臂 1 / 无 intent 基线臂 0）；坏值打
    // 诊断行整门跳过（fail loud——不跑半配置）。rootfs bootparams 同窗已
    // 生效（timer_slack/sched_slice_hz 两键）——本块后置 = 探针值覆盖产品值
    //（boot 单线程零竞态；四臂全走本通道 = 同源注入）。
    if let Some(e) = berry_hal_aarch64::fwcfg::find_file(LOADGEN_PROBE_NAME) {
        let mut buf = [0u8; 48];
        let n = e.size as usize;
        if n > 0 && n <= buf.len() && berry_hal_aarch64::fwcfg::read_to(&e, &mut buf[..n]) {
            match lg_parse_cfg(&buf[..n]) {
                Some((slack, band)) => {
                    LG_SLACK_NS.store(slack, core::sync::atomic::Ordering::Relaxed);
                    LG_BAND_ARM.store(band, core::sync::atomic::Ordering::Relaxed);
                    LG_ARMED.store(true, core::sync::atomic::Ordering::Relaxed);
                    // G5 官方覆盖面（与 bootparams `sched_slice_hz` 同一
                    // setter）：100Hz 测量档换唤醒量化分辨率——缺省 10Hz 的
                    // 100ms 粒度（v1 唤醒粒度恒 1 slice，rt_probe 首跑实录）
                    // 会把 30ms 级 slack 信号整吃进量化窗。四臂同值可比。
                    // SAFETY: boot 单线程、init 前（set_slice_hz 契约）。
                    unsafe { berry_hal_aarch64::timer::set_slice_hz(LG_SLICE_HZ) };
                    // slack 落 sched 全局（bootparams 第三键同 sink；消费点
                    // = block_current 入队 LATE-only 顺延）。
                    berry_sched::set_timer_slack_ns(slack);
                }
                None => {
                    berry_hal_aarch64::uart_puts(b"LOADGEN: bad cfg (want s=<ns>;b=<0|1|2>)\n");
                }
            }
        } else {
            berry_hal_aarch64::uart_puts(b"LOADGEN: cfg read fail\n");
        }
    }

    // CP-14 修订项（06 号 §1·02 号 §③ G 卡收编）：PI 三任务链延迟探针——
    // 配置早读。fw_cfg 具名键 `opt/berry/pilat` 在位才武装（rt/loadgen 同款
    // 「机制不是自律」；值面不解析——探针无配置轴，键在即全配置）。早读
    // 两件事：PILAT_ARMED 置位（spawn 块的自证）+ 测量档 slice_hz（与
    // loadgen 探针同值 100Hz——缺省 10Hz 的 100ms 唤醒量化窗会把 30ms 级
    // 链周期信号整吃进量化窗；探针 boot 内部可比）。
    if berry_hal_aarch64::fwcfg::find_file(PILAT_PROBE_NAME).is_some() {
        PILAT_ARMED.store(true, core::sync::atomic::Ordering::Relaxed);
        // SAFETY: boot 单线程、init 前（set_slice_hz 契约）。
        unsafe { berry_hal_aarch64::timer::set_slice_hz(PILAT_SLICE_HZ) };
    }

    // 04 号审计附记一（2026-11-17）：S5-c deadline 解冻端到端复活链探针——
    // 配置早读。fw_cfg 具名键 `opt/berry/s5cprobe` 在位才武装（pilat 同款
    // 「机制不是自律」；值面三值 g1/g2/其余，解析归 s5c_probe_mode——键在即
    // 武装不变，值只选验证模式〔arm_slice 收紧刀补审 2026-11-24〕）。早读
    // 两件事：S5C_ARMED 置位 + S5C_MODE 落模式（spawn 块与 dl 任务体消费）；
    // 不动 set_slice_hz（缺省 10Hz tick 足够：period ≥ 4 tick 量化可容——
    // 预算面真口径见探针体 S5C_BUDGET_MS 注「授片覆盖」段）。键缺席路径
    // 不进本块——指令流不变。
    if berry_hal_aarch64::fwcfg::find_file(S5C_PROBE_NAME).is_some() {
        S5C_ARMED.store(true, core::sync::atomic::Ordering::Relaxed);
        S5C_MODE.store(s5c_probe_mode(), core::sync::atomic::Ordering::Relaxed);
    }

    // ai_probe 探针刀（2026-12-04）：fw_cfg 具名键 `opt/berry/aitk` 在位 = 探针靴
    // （tools/boot-probes.sh aitk）——演示 ④ 绑表之后立刻以「别的写者」的身份再换
    // 一次表。早读只置位，动作在演示任务体里（见 [`AITK_ON`] 头注）。键缺席路径
    // 不进本块——指令流不变。
    if berry_hal_aarch64::fwcfg::find_file(AITK_PROBE_NAME).is_some() {
        AITK_ON.store(true, core::sync::atomic::Ordering::Relaxed);
    }

    // Phase 2a Step 5：IRQ 派发钩子 + timer 管线（规律 tick，**不从 IRQ 调 switch**）。
    // SAFETY: EL1、启动单线程、仅一次：取频（上方 boot 块已解析，此处幂等）并算
    // SLICE（不武装）。
    unsafe { berry_hal_aarch64::timer::init(dtb_freq) };

    // 调度域遗漏审计 S34 钉板（2026-11-24 立、2026-12-04 随 H2 并线落地）：深 park 后
    // 保 cur 支解屏蔽（ktest `timer_mask_keepcur_late`，标记 TMRMASK-K ok）。挂在此处
    // 的两个理由：保 cur 支要片长 SLICE > 0——ktest 相先于 timer::init，样本在那边无
    // 牙；就地补调 init 会让其后的 bench 测量窗走到 tick→ns 快路（icount L2 逐值门
    // 必漂）。此处仍在 cpu0_init/sched::init 之前——单线程 boot DAIF 屏蔽窗、无
    // CURRENT 面。noktest 同门：生产 boot 零行零漂移。
    if !noktest_present {
        ktest::timer_mask_keepcur_late();
    }

    // 2b-2：两忙循环任务各挂一个私有地址空间——timer 抢占切任务 = 切 TTBR0/ASID
    // （switch 路径真 churn），任务体每次打印节流点自证私有页内容（隔离金丝雀）。
    // `Box::leak`：AS 须与任务同寿（v1 任务不退出）。06 号修窗件 1（demo-face
    // 门）：task_a/b 随门让位——AS 创建下移进 spawn 门内（门关不建不占
    // ASID；sched::init 后 alloc_asid/frames = dpg::init 同款先例）。

    // S-2 前置件 2（S-2b 前移至 sched::init 前）：主核自钉 per-CPU 块
    //（TPIDR_EL1 ← SMP_CPUS[0]）——LAST_VCT per-CPU 记账（A11）+ CURRENT
    // per-CPU 主位（S-2b）的本核基座。**必须在 sched::init 之前**：init 的
    // set_current(IDLE_TASK) 经 current_slot() 落 SmpCpus[0].current 主位
    //——TPIDR 后装则先写的 static 回落位被零初始化主位覆盖（current_task()
    // 读主位恒 null）。ktest/bench 期（slot 未装）回落 static null = 现状
    // 语义逐位对齐；arm_slice/enable_irq（首 tick）前、单核机型同走（per-CPU
    // 化不分核数）。副核同款在 secondary_entry asm ⑩。
    berry_hal_aarch64::smp::cpu0_init();
    // G3-1a 主位 Some 臂直测（f4 M2 修复批）：ktest::run（:554）先于
    // cpu0_init（:583）——其五断言走的 static 回落位；此处 TPIDR_EL1 已钉，
    // 主位（SmpCpu.preempt_count@TPIDR）一次读断言补齐。静默执法（fail =
    // panic 停机冒烟自然红），零输出行保 boot 相逐行零漂移。
    assert_eq!(
        berry_sched::preempt_count(),
        0,
        "G3-1a：主位 Some 臂读通（cpu0_init 后恒 0——无人开窗）"
    );

    // Scheduler v2.0 Wave 3+4：ARMv8.4-AMUv1 免陷入探测（ID_AA64PFR0_EL1[47:44]）。
    // QEMU virt Cortex-A72（AMU=0）安全返 false 零陷入；ARMv8.4+ 真机自动激活。
    let amu_ok = berry_hal_aarch64::amu::probe_and_init();
    let _ = amu_ok;

    // G3-3 lockdep 阳性自证（g3-3b）：TPIDR 已钉、链净态；活性（真链全序
    // 八连推弹走本体）+ 合成违约阳性对照（证明「零 VIOLATION」≠「检测器
    // 死了」）。marker `LOCKDEP selftest ok` = feature 镜像专属行（default
    // 面编译消除零漂移）；FAIL 不停机——冒烟 grep 自然红。
    #[cfg(feature = "lockdep")]
    berry_hal_aarch64::lockdep::selftest();

    // SAFETY: 启动单写者、关 IRQ，ktest 已退出、所有副核尚未启动。
    // （主核 MIDR 容量已挪到 ktest::run 之前——见下方块；`install` 的 `p.caps` 仍后覆盖。）
    let routes_ok = unsafe { platform_cpu::install(platform.as_ref()) };

    // IRQ 此刻仍屏蔽（boot DAIF）；spawn 要求屏蔽态（alloc/enqueue 不可打断）。
    let mut form_panel_max_hz: u16 = 0;
    // caps 覆盖（tierface 运行期注入面）：HAL/EM 推不出的维度由内核自知量先喂——`ram_mib`
    // 从 buddy 后备池总页数来（`MemoryTier` 分级据此——之前恒 0 = M0Constrained 假象）。
    // **放在 `sched::init()` 之前**：`tier::init()` 在 sched::init 内跑，override 要先就位——
    // 单核多核同路（多核的 `smp_active` 块只做拓扑真化后的重算）。显示/电源/形态内核不知，
    // 等 K3 刀 2（DT 解析）或 user 态报（Launcher 形态——走 policy_bind 加 op）。
    {
        let (total_pages, _, _) = mm::memstat_frame_counts();
        let mut ov = berry_sched::HardwareCaps::zeroed();
        ov.ram_mib = (total_pages as u64 * berry_mm::va::PAGE_SIZE as u64 / (1024 * 1024)) as u32;
        let form = form_from_fwcfg();
        form_panel_max_hz = form.as_ref().map(|f| f.panel_max_hz).unwrap_or(0);
        if let Some(form) = form {
            ov.has_display = form.has_display;
            ov.shell_kind = form.shell_kind;
            ov.primary_width_vp = form.primary_width_vp;
            ov.panel_max_hz = form.panel_max_hz;
            ov.gpu_kind = form.gpu_kind;
            ov.power_kind = form.power_kind;
            berry_hal_aarch64::uart_puts(b"caps form shell=");
            berry_hal_aarch64::uart_put_dec(form.shell_kind as u64);
            berry_hal_aarch64::uart_puts(b" vp_w=");
            berry_hal_aarch64::uart_put_dec(form.primary_width_vp as u64);
            berry_hal_aarch64::uart_puts(b" hz=");
            berry_hal_aarch64::uart_put_dec(form.panel_max_hz as u64);
            berry_hal_aarch64::uart_puts(b" gpu=");
            berry_hal_aarch64::uart_put_dec(form.gpu_kind as u64);
            berry_hal_aarch64::uart_puts(b" power=");
            berry_hal_aarch64::uart_put_dec(form.power_kind as u64);
            berry_hal_aarch64::uart_puts(b"\n");
        }
        // K3 刀 2a：DT `simple-battery` → 电源分型。能量 > 0 时 `classify` 按能量分档（P1/P2/P3，
        // 压过形态段的 power_kind——DT 是实测描述）；有电池但 DT 没给容量（0）且形态段没说话时，
        // 保守按 P2 手机（不得当市电：省电/储备/定时器聚合全靠这一档）。只在 DT 有电池节点时打行，
        // virt 缺省 DT 无此节点——boot 相零漂移。
        if let Some(mwh) = platform.as_ref().and_then(|p| p.battery_energy_mwh()) {
            ov.battery_energy_mwh = mwh;
            if mwh == 0 && form.is_none() {
                ov.power_kind = berry_sched::PowerTier::P2MobileBattery;
            }
            berry_hal_aarch64::uart_puts(b"caps battery_mwh=");
            berry_hal_aarch64::uart_put_dec(mwh as u64);
            berry_hal_aarch64::uart_puts(b"\n");
        }
        berry_sched::commit_caps_override(ov);
        berry_hal_aarch64::uart_puts(b"caps ram_mib=");
        berry_hal_aarch64::uart_put_dec(ov.ram_mib as u64);
        berry_hal_aarch64::uart_puts(b"\n");
    }
    // 唤醒/启动 boost 窗口按**已定局的显示帧周期**自适配（切片 14 续）：`gui_hz` 在上面
    // DISP 协商处已定（fw_cfg 请求 / ramfb 自报 / 回落 60），此前 boost 窗口是固定 60 ms
    // 常量——120 Hz 面板上跨 7 帧（过头），慢面板/慢设备上不够跑完首帧合成。规则：
    // 帧周期 × 4 夹 [16, 120] ms；无显示（serial_board）时 gui_hz 不参与——保持默认 60 ms。
    // 门：显示协商成功（gui_mode）**或** form 声明了面板能力（无显示路径但形态说了面板
    // 存在——virt 无 ramfb 请求时 gui_mode=false，此前 form 的 120 Hz 面板被整体跳过）。
    let form_hz = form_panel_max_hz;
    if (gui_mode && gui_hz > 0) || form_hz > 0 {
        // 两源融合：`gui_hz` 非真值（回落 60 / 无显示）而 form 声明了更高的面板能力 → 用 form 的
        // （协商没拿到节拍真值时，boost 窗口不该按默认 60 Hz 算——120 Hz 面板上会宽 8 帧）。
        // gui_hz 真值 → 信协商节拍（面板能力只是上限）；否则取 form 声明与回落默认的较大者。
        let hz_eff = if gui_mode && gui_hz_truth { gui_hz } else { form_hz.max(if gui_mode { gui_hz } else { 0 }) };
        gui_hz_eff = hz_eff as u16;
        let frame_ns = 1_000_000_000u64 / hz_eff as u64;
        let w = berry_sched::set_wake_boost_frame_ns(frame_ns);
        berry_hal_aarch64::uart_puts(b"DVFS boost-window hz=");
        berry_hal_aarch64::uart_put_dec(hz_eff as u64);
        berry_hal_aarch64::uart_puts(b" window_us=");
        berry_hal_aarch64::uart_put_dec(w / 1000);
        berry_hal_aarch64::uart_puts(b"\n");
    }
    berry_sched::init();
    // 开机事件环里程碑 KERNEL_SCHED（契约 §6.1：sched::init 后）。
    bootface::post(berry_telface::STAGE_KERNEL_SCHED, 0);
    // 04 号审计基线缺口（2026-11-17）：switch_pair 调度器纪元基准窗——
    // berry_sched::init 与 telemetry::init 之间的唯一槽位（调度器已在 +
    // 遥测钩子未注册 = TRACE_CAP 0.0 结构性零面 + boot DAIF 屏蔽窗）。
    // `BENCH ok` 收尾行自 bench::run() 尾迁至本纪元尾恒发（n=10——随
    // W3-Q98/Q102 两基准项入册滚动；trailer 须在最后一行 BENCH 之后——
    // bench.py 的 len==done_n 收割契约）。纪元内切换先于遥测注册曾是
    // G1.5 的 tel>=switches_tt 配平悬账——2026-11-18 已收（tt 计数移入
    // 钩子在位分支，见 bench.rs run_sched_epoch 头注）。
    bench::run_sched_epoch();
    // 3-4c 遥测环：注册切换钩子（init 后、首个**被记录**切换前——bench
    // 纪元窗的切换在钩子注册前结构性零记录；rust_main 尾部的 yield_now
    // 即产生首条记录；watchdog 断言环在涨 + vct 单调）。
    telemetry::init();
    // 4-3b PI：注册 SLEEPQ 变更钩子（block 睡下后 / wake 摘队后全图重推；
    // 与 telemetry 同位——均须在首个切换前）。
    pi::init();
    // 06 号修窗件 1：task_a/task_b 忙环是「idle 窗实为满载窗」的主税源
    //（06 号 §2.2 PC 采样 task_a+0x5c ×6 直落）——demo-face 门关时两忙环
    // 不 spawn，runqueue 清空后 idle_loop 走 tickless park（mask +
    // masked-wfi），vCPU 真睡。缺席 = 现状零漂移（smoke/boot 相逐行不动）。
    if demo_face {
        let as_a: &'static aspace::MiniAspace = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            aspace::MiniAspace::new(aspace::alloc_asid(), TASK_A_MAGIC),
        ));
        let as_b: &'static aspace::MiniAspace = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            aspace::MiniAspace::new(aspace::alloc_asid(), TASK_B_MAGIC),
        ));
        berry_sched::spawn_as_spread(
            task_a,
            TASK_A_MAGIC as usize,
            b"task_a",
            as_a.ttbr0_pa,
            as_a.asid,
        );
        berry_sched::spawn_as_spread(
            task_b,
            TASK_B_MAGIC as usize,
            b"task_b",
            as_b.ttbr0_pa,
            as_b.asid,
        );
    }

    // G4-1：demand paging 内核机制自喂闭环（内核任务 faulter/pager 对——无
    // EL0 pager、无 0x21；marker `DPG ok` = smoke 裸相第 28 标记）。
    // K9 看门狗自证探针门（WDPG_PROBE_NAME 头注）：在位才置位——须早于
    // dpg::init（其内 spawn dpg_press）；缺席 = 零扰动。
    if berry_hal_aarch64::fwcfg::find_file(WDPG_PROBE_NAME).is_some() {
        dpg::arm_wdprobe();
        // 门控自证行（SOAK gate on 同款）：行在 ⟺ 探针已武装——探针自己的
        // 首行输出要等样本 1 睡满一个看门狗时限。
        berry_hal_aarch64::uart_puts(b"wdprobe gate on\n");
    }
    dpg::init();
    // 卡住看得见（stuck 面）物理臂钉板：ktest 靴（noktest 键缺席）才 spawn 这个 boot 后
    // 任务——手搭睡眠者走查一遍并断言（零输出行、收尾复位轮询记账）；缺席 = 生产靴零
    // 扰动。直接走查函数、不经轮询门，与面的开关无关。
    if !noktest_present {
        berry_sched::spawn(ktest::task_stuck_kt, 0, b"kt_stuck");
        // 入口预缺页钉板（`prefault` 模块）：同一门——ktest 靴才 spawn；按需装载的 EL0 子进程
        // 在从没碰过的页上调每个带用户缓冲的系统调用，缓冲供不上即 panic。缺席 = 生产靴零扰动。
        berry_sched::spawn(ktest::task_prefault_kt, 0, b"kt_prefault");
    }

    // ---- 方案 B（调点调度-v1.3 §9 留刀 / 调度器设计-v1.2 §测量基础设施）：
    // rwake 真 sleep/wake 唤醒基准——HDR 第二个真实消费者（首个 = ktest
    // test_hdr_wake 方案 A 忙等；本任务是它的真睡相：`block_current(0,0,
    // deadline)` 纯睡 + on_irq_tick 超时扫描唤醒，**IRQ 唤醒而非忙等** =
    // cyclictest 真口径）。门控同 rt_probe 形（R-1 判例：boot 相 bench 开销
    // 秒级，「不进 smoke 需要机制不是自律」）：fw_cfg 具名键 `opt/berry/rwake`
    // 在位才 spawn——缺席 = run/smoke/boot 相逐行零扰动（EFI 路无 fw_cfg 具名
    // 文件 = 天然缺席）；也不进 markers.sh（gated 非 smoke 面，RT ok 同族）。
    // 位置约束：ktest 后、首个用户态 spawn 前（任务书口径）；sched::init 后
    // + boot DAIF 屏蔽窗内（enable_irq 前——全体 spawn 先例共同约束）。----
    if berry_hal_aarch64::fwcfg::find_file(RWAKE_PROBE_NAME).is_some() {
        // prio 8（rt_probe/soakmon 同档裁决）：全体常驻（矩阵/console/
        // watchdog/EL0 用户全 0）之上——醒后即时出选续行（被测的唤醒延迟
        // 不掺轮转排队）；瞬态 boot bench 对（fa/ai 16/32）之下——结构性
        // 让位 = 不 preempt 它们的 RT 测量窗（rt_probe 首跑 prio 24 一次醒
        // 来就把 AIDEMO rt2 顶到 rt1×4 撞容差判例）。
        berry_sched::spawn_with(task_bench_rwake, 0, b"rwake", 8);
    }

    // 回收排水刀（2026-11-24 立、2026-12-04 随 H2 并线落地）：REAPQ churn 探针——常驻忙任务下退出回收是否还推进的整链采样（常量 REAPLB_PROBE_NAME；任务体见 rwake 段后；两幕：单忙任务占核、双忙任务靠片燃尽 tick 轮转）。
    // 门控同 rwake 形：fw_cfg 具名键 `opt/berry/reaplb` 在位才 spawn，缺席 = 其余各相逐行零扰动（EFI 路天然缺席）。
    // 注入口 = tools/smoke.sh 的 reaplb 取证相（单核、noktest 加 reaplb 两键；断言 `REAPLB ok bursts=10` 恰一次且零 `REAPLB FAIL`）——探针窗内（两幕各约 3.7 秒）忙任务以高于常驻任务的优先级压住全体 prio ≤ 8 的任务（见 REAPLB_PRIO_HOG 注），所以必须自成一次靴。
    // 位置约束同全体先例：sched::init 后 + boot DAIF 屏蔽窗内（enable_irq 前）。
    if berry_hal_aarch64::fwcfg::find_file(REAPLB_PROBE_NAME).is_some() {
        // storm 门族惯例（ITW gate on 同款）：行在 ⟺ 门态可 grep 判别；缺席侧零行。
        berry_hal_aarch64::uart_puts(b"REAPLB gate on\n");
        berry_sched::spawn_with(task_reaplb, 0, b"reaplb", REAPLB_PRIO_DRIVER);
    }

    // REAPSMP 探针（回收排水刀评审 S-1、S-2：副核回收让点与杀链条目跨核入槽的 -smp 2 门控探针；常量 REAPSMP_PROBE_NAME，任务体见 REAPLB 探针段后）：fw_cfg 具名键 `opt/berry/reapsmp` 在位才武装，缺席 = 各相逐行零扰动。须配 `-smp 2`——单核靴没有副核，忙任务永远不上核，驱动任务等满 8 秒打 `REAPSMP FAIL timeout`。
    // 位置约束：须早于 smp_bringup——副核进 park 环之前要读到已就位的忙任务盒；同全体 spawn 先例 sched::init 后 + boot DAIF 屏蔽窗内。
    // 忙任务不走 spawn：内核任务经 place() 恒落 CPU0 的环，要由副核自己挂环（见 secondary_main）；这里只造盒（忙任务一枚、第一幕的占位盒一枚、第二幕的占位盒一批）、存槽，并在 CPU0 起驱动任务（两幕的判决行由它打——UART 单写者，副核不打印）。
    if berry_hal_aarch64::fwcfg::find_file(REAPSMP_PROBE_NAME).is_some() {
        // storm 门族惯例：行在 ⟺ 门态可 grep 判别；缺席侧零行。
        berry_hal_aarch64::uart_puts(b"REAPSMP gate on\n");
        // 忙任务盒：家核写 1——判完长睡后，超时唤醒按家核回 CPU1 的环。
        let busy: &'static mut berry_sched::Task =
            alloc::boxed::Box::leak(berry_sched::Task::new_kernel_with_as(
                task_reapsmp_busy,
                0,
                b"reapsmp_busy",
                0,
                0,
            ));
        busy.prio_base = REAPSMP_PRIO_BUSY;
        busy.prio_effective = REAPSMP_PRIO_BUSY;
        busy.home_cpu = 1;
        // 占位盒：家核同写 1——它由 CPU1 压队，归属与压队核一致。
        let dummy: &'static mut berry_sched::Task =
            alloc::boxed::Box::leak(berry_sched::Task::new_kernel_with_as(
                task_reapsmp_dummy,
                0,
                b"reapsmp_dummy",
                0,
                0,
            ));
        dummy.home_cpu = 1;
        REAPSMP_BUSY.store(busy as *mut berry_sched::Task, core::sync::atomic::Ordering::Relaxed);
        REAPSMP_DUMMY.store(dummy as *mut berry_sched::Task, core::sync::atomic::Ordering::Relaxed);
        // 第二幕的占位盒（一批）：家核写 1、由 CPU0 上的驱动任务成批压队——条目按家核落 CPU1 的槽，每枚随行一发发往 CPU1 的踢（深 park 的 CPU1 由它叫醒排水；踢的发送数是判据，必要性不是）。
        let mut xdummies: alloc::vec::Vec<*mut berry_sched::Task> = alloc::vec::Vec::new();
        for _ in 0..REAPSMP_X_BURST {
            let xdummy: &'static mut berry_sched::Task =
                alloc::boxed::Box::leak(berry_sched::Task::new_kernel_with_as(
                    task_reapsmp_dummy,
                    0,
                    b"reapsmp_xdummy",
                    0,
                    0,
                ));
            xdummy.home_cpu = 1;
            xdummies.push(xdummy as *mut berry_sched::Task);
        }
        let xdummies: &'static mut [*mut berry_sched::Task] =
            alloc::boxed::Box::leak(xdummies.into_boxed_slice());
        REAPSMP_XDUMMIES.store(xdummies.as_mut_ptr(), core::sync::atomic::Ordering::Relaxed);
        // 指针都先落、门后开：副核 Acquire 读到门真即可取到指针。
        REAPSMP_ON.store(true, core::sync::atomic::Ordering::Release);
        berry_sched::spawn_with(task_reapsmp_driver, 0, b"reapsmp", REAPLB_PRIO_DRIVER);
    }


    // 舰队/服务段通道与表原语统一引入（原舰队段内三处就地 use 收编提前——
    // 06 号修窗件 1 起 demo-face 门把舰队段整段让位，console/pi/intent/fa/
    // svcmgr/ai 等保留段仍消费这些名字，import 属函数作用域非门内物）。
    use crate::channel::ChannelEnd;
    use handle::{
        HandleTable, KernelObj, ObjType, RIGHT_DUPLICATE, RIGHT_MANAGE, RIGHT_MAP, RIGHT_RECV,
        RIGHT_SEND, RIGHT_SIGNAL, RIGHT_TRANSFER,
    };

    // 2b-4（§5.1 第 5 步收官）：首批 EL0 用户进程 + G1.5 隔离关卡（good 打
    // 'u'——syscall 往返在 EL0 生效的活证；rogue_ptr 野指针自作死只死自己
    //〔user_fault_exit〕；abuser 坏 handle 滥用 → **-EBADF 存活**——3-1 撤
    // 「畸形号杀」政策：syscall 层错误一律错误码自理）。**06 号修窗件 1：本段
    // 的 build/表/插入/spawn 连同 watchdog 整体挂 demo-face 门，移至下方
    // console 服务段之后的单一门内块**（good/abuser/spawner/waiter/pinger/
    // ponger 是稳态打字永不退的 EL0 演示舰——06 号 §0-1 主根因第 2 支；
    // 门关时 runqueue 清空才可达 tickless idle）。

    // 4-5a：console 服务通道——**首个服务循环**（v1 留内核任务形态：用户态无
    // MMIO 映射，输出须经内核代劳，ADR「启动关键暂留内核」；4-5b svcmgr 落地
    // 后用户服务的通道面/循环形状与此同构）。**console 挂 leak 私有表**
    // （spawn_with_tag——4-4 随附「4-5 前置补丁」方向：常驻内核服务不睡共享
    // BOOTSTRAP_HT，PI 受捐判定只看自己的表）+ 稳态等待走 **wait_many
    // （WAIT_ANY）**——PI 双保险（私有表断错捐喷洒、哨兵断 donor 边，详见
    // spawn 处说明，勿改回 wait_one(endK)）。endU（发端 ObjRef）以 insert_ref
    // 落各用户表（RIGHT_SEND|RIGHT_TRANSFER——TRANSFER 支持下游 dup 转赠）
    // ——**用户打印全部改走真 IPC**（HAL 调试槽
    // 0xFE/0xFF 退役）。通道 opt-out（4-3c 五件套之 4）：固定优先级系统服务
    // 不借入调用方 intent。发送侧 -EBUSY/-EAGAIN 重试（用户模板，EL0 可抢占
    // 有界）、服务侧 wait READABLE → drain 循环。
    let ct: &'static mut HandleTable =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
    // 建对即插两端：endK 落 console 私有表、endU 落内核侧表（取 ObjRef 后
    // `insert_ref` 分发各用户表）。两端均携 TRANSFER（Zircon 新 handle 默认
    // 携位模型——send 随行预检 4-4b 起执法；console 发端会经 dup 转赠下游
    //（spawner/svcmgr 模板），去位即断赠链）。
    let h_end_k = ct
        .insert(
            KernelObj::Channel(
                crate::channel::ChannelEnd::try_unpaired(true).expect("main: 建 console 收端"),
            ),
            handle::RIGHT_RECV | handle::RIGHT_TRANSFER,
        )
        .expect("main: console 收端进私有表");
    let h_end_u = syscall::bootstrap_table()
        .insert(
            KernelObj::Channel(
                crate::channel::ChannelEnd::try_unpaired(true).expect("main: 建 console 发端"),
            ),
            handle::RIGHT_SEND | handle::RIGHT_TRANSFER,
        )
        .expect("main: console 发端进内核侧表");
    let (pk, pu) = (
        ct.get_raw(h_end_k, handle::ObjType::Channel, 0)
            .expect("main: 取 console 收端 ObjRef")
            .0,
        syscall::bootstrap_table()
            .get_raw(h_end_u, handle::ObjType::Channel, 0)
            .expect("main: 取 console 发端 ObjRef")
            .0,
    );
    // SAFETY: 两端刚 insert + get_raw 过（在表、类型 Channel）——pair 完成互钉。
    unsafe { crate::channel::ChannelEnd::pair(pk, pu) };
    // 先于用户矩阵入队（RR 序早 → 早起服务）；消息纯字节不携带 handle。
    //
    // **稳态等待走 wait_many（WAIT_ANY）而非 wait_one(endK)——PI donor 边规避**
    // （4-5a 排障实证）：4-3b 的受捐判定对内核任务取**共享内核侧表**粒度
    // （ktest J 段「共享表粒度」固化的设计语义）——pi_client(32) 阻塞期间，
    // 凡睡着的内核任务（含当时挂共享表的 console）都「名义持有」其 peer 端而
    // 受捐 32；若 console 直睡 endK:READABLE（内核派生位），它自己又构成
    // donor 边（peer=endU、need SEND），把受捐额**级联给所有持 console 发端的
    // 用户进程**——waiter 冻结 32 后永不入睡，4-3a 严格优先把永不入睡的
    // prio-0 waker 永久饿死（sleeper 路径 2 无人唤、BLOCK ok 永不出现）。
    // 两道修法正交共存：①私有表（spawn_with_tag——受捐只看自己的表，错捐
    // 喷洒断根，fa bench/其他共享表 donor 不再波及 console）；②`donor_edge`
    // 对 WAIT_ANY 一律 None（4-2b「v2 收口」既有语义）——console 借
    // wait_many+哑 Event（ponger 4-2b 同款对照项习语）主动退出 v1 donor 面；
    // 高优 client 阻塞 console-full 时对本服务的真实捐赠不受影响（受捐方向
    // 不经 wait 对象）。
    let h_dummy_ev = ct
        .insert(
            KernelObj::Event(crate::event::Event::new()),
            handle::RIGHT_SIGNAL,
        )
        .expect("main: console 哑 Event 进私有表");
    // arg 打包（pi_server 同款）：高 32 位哑 Event、低 32 位 endK——均 console
    // 私有表本地值（SVC 经 caller_table tag≠0 分支落到本表解析）。
    // prio 0（S-2b fix5 回滚）：消费者提优先在「生产有限」时成立——双核副核
    // 无界生产下 console 排空即被填满 = 8 层常驻，0 层验收任务（BLOCK/INTENT/
    // SVC/DEMO 宿主）全饿（fix5 轮实锤）。正解在源头限频（park 派发 mod4，
    // sched.rs），console 与生产者同层靠轮转分槽。
    berry_sched::spawn_with_tag(
        task_console,
        ((h_dummy_ev as usize) << 32) | h_end_k as usize,
        b"console",
        0,
        ct as *mut HandleTable as usize,
    );

    // P5 A-1：内核 RX 中断接线——console 的 wait_many 扩第三项（RX Event），
    // IRQ 侧「RX 到数据」→ 置位 + wake_matching 唤醒 console 消费（HAL
    // `uart.rs` 静态环 + `set_rx_notify` 槽；使能在 main 尾注册块）。RX
    // Event = console 私有表**第 3 插**（endK 首插/哑 Event 第 2 插之后），
    // 表序定值断言（4-2b/4-5a 惯例——错值 boot 期炸响，非静默错 handle）。
    let h_rx_ev = ct
        .insert(
            KernelObj::Event(crate::event::Event::new()),
            handle::RIGHT_SIGNAL,
        )
        .expect("main: RX Event 进 console 私有表");
    assert_eq!(
        h_rx_ev, 0x0001_0003,
        "main: console 表 RX Event 须槽 3/代号 1（第 3 插定值，console 读静态槽依赖）"
    );
    let p_rx = ct
        .get_raw(h_rx_ev, handle::ObjType::Event, 0)
        .expect("main: 取 RX Event ObjRef")
        .0;
    // 钉住（4-1 睡眠钉住纪律的静态版）：IRQ 侧裸用 ObjRef——retain 后永不
    // release = 有意泄漏（同 Box::leak 表惯例）。睡眠钉住防「全表 handle 被
    // 关光后 waker 解引用悬空」；本对象永不 close、_IRQ 也永不撒手，双保险。
    // SAFETY: boot 单线程；刚 get_raw 过（在表、类型 Event）。
    unsafe { (*p_rx.as_ptr()).retain() };
    // 静态槽传递（spawn arg 已满：hi32 哑 Event + lo32 endK——INTENT_H 同款
    // 惯例）：handle 给 console 任务读、ObjRef 给 IRQ 通知（rx_irq_notify 置位）
    // 与 console 清位（rx_ev_clear）共用。
    // SAFETY: boot 单线程写、先于一切任务与 IRQ 读（单核 DAIF 屏蔽窗 = 无竞态）。
    unsafe {
        *core::ptr::addr_of_mut!(RX_EV_H) = h_rx_ev;
        *core::ptr::addr_of_mut!(RX_EV_REF) = Some(p_rx);
    }

    // P5 A-2：bsh stdin 通道对的 console 面（endK2）——console 私有表**第 4
    // 插**（endK=1/哑 Event=2/RX Event=3 之后，定值断言惯例）。console 持
    // RIGHT_SEND（键盘完整行转发给 bsh）；对端 endB2 落 svcmgr 表（svcmgr 段
    // 插入并 pair——两表异地、配对延到后插入侧；boot 单线程，中间无人能发）。
    // spawn arg 已满 → handle 走静态槽 `BSH_IN_H`（RX_EV_H 同款惯例）。
    // 通道 opt-out（console 对同款）：系统服务转发键盘不借出 intent。
    let h_end_k2 = ct
        .insert(
            KernelObj::Channel(
                crate::channel::ChannelEnd::try_unpaired(true).expect("main: 建 bsh-stdin console 端"),
            ),
            handle::RIGHT_SEND,
        )
        .expect("main: bsh-stdin console 端进私有表");
    assert_eq!(
        h_end_k2, 0x0001_0004,
        "main: console 表 endK2 须第 4 插 0x0001_0004（console 读静态槽依赖）"
    );
    // SAFETY: boot 单线程写、先于 console 任务读（同 RX_EV_H 口径）。
    unsafe {
        *core::ptr::addr_of_mut!(BSH_IN_H) = h_end_k2;
    }

    // ---- 06 号修窗件 1：EL0 演示舰队单一门内块（demo-face）----
    // 门内 = 上方 2b-4 段移入的 build/表 + 本段插入/spawn + watchdog：
    // good 'u'/abuser 'S'/spawner-pong 'C''s'（稳态打字永不退）+ rogue_ptr
    // （G1.5 验收样本，即死但属舰队故事面）+ watchdog（G1.5 验收看门狗——
    // 断言舰队金丝雀活性〔console 排水/switches 增长、rogue_ptr 被杀〕，
    // 舰队缺席则 2000 轮忙等后 panic，结构性依赖舰队故随舰同门）。
    // waiter 'W'/pinger 'P'/ponger 'p' 见下方各自门内块。
    if demo_face {
        let up_good =
            user::UserProcess::build(user::user_good_code(), user::USER_MAGIC);
        let up_rogue_ptr =
            user::UserProcess::build(user::user_rogue_ptr_code(), user::USER_MAGIC);
        let up_abuser =
            user::UserProcess::build(user::user_abuser_code(), user::USER_MAGIC);
        let up_spawner =
            user::UserProcess::build(user::user_spawner_code(), user::USER_MAGIC);

        // 3-4a：per-process 表拆分——每个 boot 手搭用户进程一张 leak 常驻表
        //（任务 tag 指向它，EL0 syscall 派发到自己的表；v1 无进程退出，表同寿）。
        let ht_good: &'static mut HandleTable = alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let ht_rogue: &'static mut HandleTable = alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let ht_abuser: &'static mut HandleTable = alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let ht_spawner: &'static mut HandleTable = alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let (tag_good, tag_rogue, tag_abuser, tag_spawner) = (
            ht_good as *mut HandleTable as usize,
            ht_rogue as *mut HandleTable as usize,
            ht_abuser as *mut HandleTable as usize,
            ht_spawner as *mut HandleTable as usize,
        );

        // 3-2：good 的 root Vmar 进**它自己的表** = 首能力（能力模型 §5「第一个
        // 能力从哪来」——用户拿自己的地址空间根，MAP|MANAGE|DUPLICATE）。handle
        // 作 spawn arg → 入口 x0 → good 的 3-2 验收链经真 syscall map 读写自己的
        // VMO（全链落在 good 自己的表里——per-process 拆分后其余进程看不见）。
        let good_vmar = up_good.vmar.take().expect("main: good vmar");
        let good_vmar_h = ht_good
            .insert(KernelObj::Vmar(good_vmar), RIGHT_MAP | RIGHT_MANAGE | RIGHT_DUPLICATE)
            .expect("main: 插 root Vmar 进 good 表");
        // 4-5a：console 发端 append 进 good 表（vmar 后首插 = 槽 2/代号 1）——
        // good 模板硬编码依赖，boot 断言即防线（漂移 → boot 期炸响）。
        let h_cu_good = ht_good
            .insert_ref(pu, handle::RIGHT_SEND | handle::RIGHT_TRANSFER)
            .expect("main: console 发端进 good 表");
        assert_eq!(h_cu_good, 0x0001_0002, "main: good 表 console 须槽 2/代号 1（模板硬编码）");

        // 4-5a：abuser/spawner 的 console 发端 = 各表**首插**（0x0001_0001）——入口
        // x0 改传之（原 0；两模板自带 handle 都在运行期创建，首插槽位无既有依赖）。
        // spawner 位补 DUPLICATE（P3-1 dup 执法：模板 dup(console, SEND|TRANSFER)
        // 转赠子进程须源持 DUP；abuser 模板不 dup，保持最小授能不带位）。
        let h_cu_abuser = ht_abuser
            .insert_ref(pu, handle::RIGHT_SEND | handle::RIGHT_TRANSFER)
            .expect("main: console 发端进 abuser 表");
        let h_cu_spawner = ht_spawner
            .insert_ref(pu, handle::RIGHT_SEND | handle::RIGHT_TRANSFER | handle::RIGHT_DUPLICATE)
            .expect("main: console 发端进 spawner 表");
        berry_sched::spawn_user(user::USER_CODE_VA, good_vmar_h as usize, user::USER_STACK_TOP,
                              b"user_good", up_good.ttbr0_pa, up_good.asid, tag_good);
        berry_sched::spawn_user(user::USER_CODE_VA, 0, user::USER_STACK_TOP,
                              b"user_rogue_ptr", up_rogue_ptr.ttbr0_pa, up_rogue_ptr.asid, tag_rogue);
        berry_sched::spawn_user(user::USER_CODE_VA, h_cu_abuser as usize, user::USER_STACK_TOP,
                              b"user_abuser", up_abuser.ttbr0_pa, up_abuser.asid, tag_abuser);
        // 3-3/3-4 验收：spawner 经真 syscall 创建第二个进程；process_start 的
        // bootstrap 迁移把「礼物 VMO」handle 送进子进程表（子入口 x0 收到后读出
        // 魔数自证——跨进程能力流动，见 user.rs spawner 模板注释）。
        berry_sched::spawn_user(user::USER_CODE_VA, h_cu_spawner as usize, user::USER_STACK_TOP,
                              b"user_spawner", up_spawner.ttbr0_pa, up_spawner.asid, tag_spawner);
        berry_sched::spawn(user::watchdog, 0, b"watchdog");
    }
    // 4-0 验收（`IPC设计.md` Phase 4 拆步表）：sleeper/waker 对打——超时自醒
    // （'T'）+ 条件唤醒（'K'）双路径全绿打 `BLOCK ok`（smoke 第 14 标记）。
    // ktest 在 sched::init 前跑不能睡，睡眠面只能走 boot spawn 活证。
    // 开机双模式 §9：生产形不起这一对。waker 等 sleeper 走完两条路径的方式是在
    // 最高优先级上忙转，别的任务只能等它的时间片到期——2026-11-30 在内核里加了
    // 诊断行的自检形一靴实测，它忙转了三段共 340 毫秒（191、148、1.4）。生产形
    // 没有 `BLOCK ok` 标记；watchdog（挂在演示面门内）的唤醒环断言以
    // BLOCK_BOOT_DONE 为门槛，不起这一对就恒不验（两条路径的覆盖留在自检形）。
    if !prod_form() {
        berry_sched::spawn(task_sleeper, 0, b"sleeper");
        berry_sched::spawn(task_waker, 0, b"waker");
    }

    // 4-1 验收（`IPC设计.md` Phase 4 拆步表 4-1）：阻塞 object_wait_one——
    // waiter（EL0）三路（超时 -ETIMEDOUT / poll 命中回写全满足集 / 真睡被
    // signal 唤醒）+ waker2（内核任务）经真 SVC signal 内核侧表 handle。
    // 同一 Event **双表挂同一 ObjRef**（insert_ref）——signal 侧与 wait 侧各
    // 持自己表的 handle（能力跨表互通的活证，匹配键 = ObjRef 地址）。
    // 06 号修窗件 1：waiter 'W' 是 EL0 演示舰常驻打字员（稳态三路全过仍
    // 循环打 'W' 永不退）——挂 demo-face 门；waker2 是本验收的司机（信号
    // 无对端即验收失去意义），与其 Event 同门让位。
    if demo_face {
        let up_waiter =
            user::UserProcess::build(user::user_waiter_code(), user::USER_MAGIC);
        let ht_waiter: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let h_ev_kernel = syscall::bootstrap_table()
            .insert(KernelObj::Event(event::Event::new()), RIGHT_SIGNAL)
            .expect("main: Event 进内核侧表");
        let (ev_ptr, _) = syscall::bootstrap_table()
            .get_raw(h_ev_kernel, ObjType::Event, 0)
            .expect("main: 取 Event ObjRef");
        let h_ev_waiter = ht_waiter
            .insert_ref(ev_ptr, RIGHT_SIGNAL)
            .expect("main: Event 进 waiter 表（同一 ObjRef）");
        // 4-5a：console 发端 append（Event 后首插 = 槽 2/代号 1）——waiter 模板硬编码。
        let h_cu_waiter = ht_waiter
            .insert_ref(pu, handle::RIGHT_SEND | handle::RIGHT_TRANSFER)
            .expect("main: console 发端进 waiter 表");
        assert_eq!(h_cu_waiter, 0x0001_0002, "main: waiter 表 console 须槽 2/代号 1（模板硬编码）");
        berry_sched::spawn_user(user::USER_CODE_VA, h_ev_waiter as usize, user::USER_STACK_TOP,
                              b"user_waiter", up_waiter.ttbr0_pa, up_waiter.asid,
                              ht_waiter as *mut HandleTable as usize);
        berry_sched::spawn(task_waker2, h_ev_kernel as usize, b"waker2");
    }

    // 4-2 验收（`IPC设计.md` Phase 4 拆步表 4-2）：pinger/ponger 两 EL0 进程经
    // channel 阻塞链对打——pinger（endA：RIGHT_SEND）send 灌到 -EBUSY →
    // wait_one(WRITABLE) 阻塞 → ponger（endB：RIGHT_RECV）recv 腾位唤醒 →
    // 补发成功打 `CHAIN ok`（smoke 第 16 标记）。两端各进**对方进程的表**
    //（`channel_create` 建对语义的 boot 手搭版：两表 insert + `pair` 互钉）。
    // 06 号修窗件 1：pinger 'P'/ponger 'p' 验收毕进稳态节流对打环（永不退）
    // ——EL0 演示舰成员，挂 demo-face 门（表/通道对/哑 Event 同让）。
    if demo_face {
        let up_pinger =
            user::UserProcess::build(user::user_pinger_code(), user::USER_MAGIC);
        let up_ponger =
            user::UserProcess::build(user::user_ponger_code(), user::USER_MAGIC);
        let ht_pinger: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let ht_ponger: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let h_end_a = ht_pinger
            .insert(
                KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("main: 建 endA")),
                RIGHT_SEND,
            )
            .expect("main: endA 进 pinger 表");
        // 4-5a：console 发端 append（endA 后首插 = 槽 2/代号 1）——pinger 模板硬编码。
        let h_cu_pinger = ht_pinger
            .insert_ref(pu, RIGHT_SEND | RIGHT_TRANSFER)
            .expect("main: console 发端进 pinger 表");
        assert_eq!(h_cu_pinger, 0x0001_0002, "main: pinger 表 console 须槽 2/代号 1（模板硬编码）");
        let h_end_b = ht_ponger
            .insert(
                KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("main: 建 endB")),
                RIGHT_RECV,
            )
            .expect("main: endB 进 ponger 表");
        let (pa, pb) = (
            ht_pinger.get_raw(h_end_a, ObjType::Channel, 0).expect("main: 取 endA ObjRef").0,
            ht_ponger.get_raw(h_end_b, ObjType::Channel, 0).expect("main: 取 endB ObjRef").0,
        );
        // SAFETY: 两端刚 insert + get_raw 过（在表、类型 Channel）——pair 完成互钉。
        unsafe { ChannelEnd::pair(pa, pb) };
        // 4-2b：哑 Event 进 ponger 表——wait_many 稳态等待的对照项（只入数组、
        // 永不 signal；等 1<<32 位 = 永不命中）。boot 直插定值断言：ponger 模板把
        // 该 handle 硬编为 0x0001_0002（表内第 2 插 = 槽 2/代号 1）——表序有变须同步
        // 模板（断言即防线，错值 → wait_many -EBADF → ponger 自陷被杀 → MANY 缺失）。
        let h_evt_ponger = ht_ponger
            .insert(KernelObj::Event(crate::event::Event::new()), RIGHT_SIGNAL)
            .expect("main: 哑 Event 进 ponger 表");
        assert_eq!(
            h_evt_ponger, 0x0001_0002,
            "main: ponger 表哑 Event 须为槽 2/代号 1（ponger 模板硬编码依赖）"
        );
        // 4-5a：console 发端 append（endB + 哑 Event 后 = 槽 3/代号 1）——ponger 模板硬编码。
        let h_cu_ponger = ht_ponger
            .insert_ref(pu, RIGHT_SEND | RIGHT_TRANSFER)
            .expect("main: console 发端进 ponger 表");
        assert_eq!(h_cu_ponger, 0x0001_0003, "main: ponger 表 console 须槽 3/代号 1（模板硬编码）");
        berry_sched::spawn_user(user::USER_CODE_VA, h_end_a as usize, user::USER_STACK_TOP,
                              b"user_pinger", up_pinger.ttbr0_pa, up_pinger.asid,
                              ht_pinger as *mut HandleTable as usize);
        berry_sched::spawn_user(user::USER_CODE_VA, h_end_b as usize, user::USER_STACK_TOP,
                              b"user_ponger", up_ponger.ttbr0_pa, up_ponger.asid,
                              ht_ponger as *mut HandleTable as usize);
    }

    // 4-3b 验收（`IPC设计.md` Phase 4 拆步表 4-3 前半）：PI 捐赠三任务链——
    // pi_client（prio 32，donor）send 灌满后 wait WRITABLE 阻塞；pi_server
    //（prio 0，持 recv 端 endS）阻塞在 Event E 上（受捐方——有界队列把 QNX
    //「双方同睡一个 channel」解耦，接收方持 handle 可睡任何对象，捐赠边靠
    // handle 表反查）；pi_probe 睡 5 slice 后断言 server 被捐到 eff=32、
    // signal E 放行，打 `PI ok`（smoke 第 18 标记）。三者全走真 SVC（EL1
    // 入口与 EL0 同权，3-1）；边闭合时序：client(32) 先跑睡 send-wait →
    // server 跑睡 E（block 钩子重推成边）→ probe 醒断言。
    //（RIGHT_SEND/RECV、ChannelEnd、ObjType、RIGHT_SIGNAL 均已在本函数
    // 更早的 use 里。）
    let h_end_c = syscall::bootstrap_table()
        .insert(KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("main: 建 endC")),
                RIGHT_SEND)
        .expect("main: endC 进内核侧表");
    let h_end_s = syscall::bootstrap_table()
        .insert(KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("main: 建 endS")),
                RIGHT_RECV)
        .expect("main: endS 进内核侧表");
    let (pc, ps) = (
        syscall::bootstrap_table().get_raw(h_end_c, ObjType::Channel, 0)
            .expect("main: 取 endC ObjRef").0,
        syscall::bootstrap_table().get_raw(h_end_s, ObjType::Channel, 0)
            .expect("main: 取 endS ObjRef").0,
    );
    // SAFETY: 两端刚 insert + get_raw 过（在表、类型 Channel）——pair 完成互钉。
    unsafe { ChannelEnd::pair(pc, ps) };
    let h_ev_pi = syscall::bootstrap_table()
        .insert(KernelObj::Event(event::Event::new()), RIGHT_SIGNAL)
        .expect("main: PI Event 进内核侧表");
    // arg 打包（spawn 只有单 usize 参）：server = (h_ev_pi << 32) | h_end_s；
    // probe = h_ev_pi；client = h_end_c。
    berry_sched::spawn(task_pi_server,
        ((h_ev_pi as usize) << 32) | h_end_s as usize, b"pi_server");
    berry_sched::spawn(task_pi_probe, h_ev_pi as usize, b"pi_probe");
    berry_sched::spawn_with(task_pi_client, h_end_c as usize, b"pi_client", 32);

    // 4-3b 钩子发射口径验收（零命中唤醒不发睡眠队列钩子）：司机 piwh 加两个
    // 帮手（哨兵帮手由司机在第 ③ 步前派生）。通道对只给捐赠者帮手睡——永不
    // 置位，收尾由司机定向唤醒放行。撞桶唤醒键 K2 在此按 `wait_bucket` 搜出。
    let h_piwh_c = syscall::bootstrap_table()
        .insert(KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("main: 建 piwh 端 C")),
                RIGHT_SEND | RIGHT_RECV)
        .expect("main: piwh 端 C 进内核侧表");
    let h_piwh_s = syscall::bootstrap_table()
        .insert(KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("main: 建 piwh 端 S")),
                RIGHT_SEND | RIGHT_RECV | crate::handle::RIGHT_TRANSFER)
        .expect("main: piwh 端 S 进内核侧表");
    let (pc2, ps2) = (
        syscall::bootstrap_table().get_raw(h_piwh_c, ObjType::Channel, 0)
            .expect("main: 取 piwh 端 C ObjRef").0,
        syscall::bootstrap_table().get_raw(h_piwh_s, ObjType::Channel, 0)
            .expect("main: 取 piwh 端 S ObjRef").0,
    );
    // SAFETY: 两端刚 insert + get_raw 过（在表、类型 Channel）——pair 完成互钉。
    unsafe { ChannelEnd::pair(pc2, ps2) };
    let piwh_k1 = core::ptr::addr_of!(PIWH_KEY) as usize;
    let piwh_gap = (1..=4096usize)
        .find(|g| berry_wqmatch::keyroute::wait_bucket(piwh_k1 + 8 * g) == berry_wqmatch::keyroute::wait_bucket(piwh_k1))
        .expect("main: piwh 撞桶键（4096 步内必有同桶者）");
    PIWH_GAP.store(piwh_gap, core::sync::atomic::Ordering::Relaxed);
    let piwh_ec = pc2.as_ptr() as usize;
    // 司机第 ④ 步转移随行句柄用的通道对（两端都在内核侧表；没人等它——收发
    // 的唤醒恒零命中，重推计数的增量只能来自转移两步的显式重推）。随行的是
    // 捐赠者通道对端 S 的句柄（带转移权）。
    let h_piwh_m0 = syscall::bootstrap_table()
        .insert(KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("main: 建 piwh 转移端 0")),
                RIGHT_SEND | RIGHT_RECV)
        .expect("main: piwh 转移端 0 进内核侧表");
    let h_piwh_m1 = syscall::bootstrap_table()
        .insert(KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("main: 建 piwh 转移端 1")),
                RIGHT_SEND | RIGHT_RECV)
        .expect("main: piwh 转移端 1 进内核侧表");
    let (pm0, pm1) = (
        syscall::bootstrap_table().get_raw(h_piwh_m0, ObjType::Channel, 0)
            .expect("main: 取 piwh 转移端 0 ObjRef").0,
        syscall::bootstrap_table().get_raw(h_piwh_m1, ObjType::Channel, 0)
            .expect("main: 取 piwh 转移端 1 ObjRef").0,
    );
    // SAFETY: 两端刚 insert + get_raw 过（在表、类型 Channel）——pair 完成互钉。
    unsafe { ChannelEnd::pair(pm0, pm1) };
    PIWH_CHAN.store(h_piwh_m0 as u64 | (h_piwh_m1 as u64) << 32, core::sync::atomic::Ordering::Relaxed);
    PIWH_CARRY.store(h_piwh_s, core::sync::atomic::Ordering::Relaxed);
    PIWH_RECV_OBJ.store(pm1.as_ptr() as usize, core::sync::atomic::Ordering::Relaxed);
    berry_sched::spawn_with(task_piwh_w, piwh_k1, b"piwh_w", 5);
    berry_sched::spawn_with(task_piwh_d, piwh_ec, b"piwh_d", 5);
    berry_sched::spawn_with(task_piwh, piwh_ec, b"piwh", 4);

    // 4-3c 验收（`IPC设计.md` Phase 4 拆步表 4-3 后半，intent 五件套落地）：
    // 六内核任务全真 SVC——driver(0x02) 三发 → mid(0x04) recv 借入 0x02 / 借入
    // 转发 hop+1 / opt-out 通道 recv 回落 → sinkA(0x03) 收转发件（hop==1 = mid
    // 借入转发的活证，eff==0x02）→ slow(0x04) 借入后睡 200ms 超每跳预算 50ms，
    // 转发降级（装自己的 0x04；借入字段保持——无回落事件）→ sinkB(0x03) 吃
    // 两条 boot 伪造超帽消息（hop 帽 / 链累计封顶，拒传播回落）→ probe 睡
    // 8 slice 遍历 SLEEPQ 断言四睡眠者字段 + 遥测三计数器，打 `INTENT ok`
    //（smoke 第 19 标记）后 exit。通道全走内核侧表（boot 手搭版，单核 IRQ
    // 屏蔽窗 = 无竞态）；CH3 置 options bit0（opt-out）；伪造消息绕过 send 直
    // 压收端队列——超帽样本的确定性触发（队列 boot 期必空不满）。
    let mk_it_chan = |no_intent: bool| -> (u32, u32) {
        let hs = syscall::bootstrap_table()
            .insert(KernelObj::Channel(
                ChannelEnd::try_unpaired(no_intent).expect("main: 建 it send 端")),
                RIGHT_SEND)
            .expect("main: it send 端进内核侧表");
        let hr = syscall::bootstrap_table()
            .insert(KernelObj::Channel(
                ChannelEnd::try_unpaired(no_intent).expect("main: 建 it recv 端")),
                RIGHT_RECV)
            .expect("main: it recv 端进内核侧表");
        let (ps, pr) = (
            syscall::bootstrap_table().get_raw(hs, ObjType::Channel, 0)
                .expect("main: 取 it send ObjRef").0,
            syscall::bootstrap_table().get_raw(hr, ObjType::Channel, 0)
                .expect("main: 取 it recv ObjRef").0,
        );
        // SAFETY: 两端刚 insert + get_raw 过（在表、类型 Channel）——pair 完成互钉。
        unsafe { ChannelEnd::pair(ps, pr) };
        (hs, hr)
    };
    let (h_d1, h_m1) = mk_it_chan(false);   // CH1 driver → mid（首手 0x02）
    let (h_m2, h_a2) = mk_it_chan(false);   // CH2 mid → sinkA（借入转发 hop=1）
    let (h_d3, h_m3) = mk_it_chan(true);    // CH3 opt-out（bit0）——拒借回落面
    let (_h_x4a, h_b4a) = mk_it_chan(false); // CH4a 伪造 hop 帽样本（发送端闲置）
    let (_h_x4b, h_b4b) = mk_it_chan(false); // CH4b 伪造链累计封顶样本
    let (h_d5, h_l5) = mk_it_chan(false);   // CH5 driver → slow（借入后超预算）
    let (h_l6, h_b6) = mk_it_chan(false);   // CH6 slow → sinkB（降级转发件）
    // 伪造消息直压收端队列（LC 档 0x01 载荷——帽子拦下才不至抬档）：
    // hop=8 恰顶跳数帽；acc = 链封顶 +1ns 恰超累计帽。两道帽的 recv 结算
    // 拒传播路径由此确定性触发（不赌 send 快照路径）。
    let push_forged = |hr: u32, meta: berry_sched::MsgIntent| {
        let p = syscall::bootstrap_table().get_raw(hr, ObjType::Channel, 0)
            .expect("main: 取伪造收端 ObjRef").0;
        let mut m = crate::channel::Message::new();
        m.bytes[..4].copy_from_slice(b"ITK!");
        m.nbytes = 4;
        m.meta = meta;
        // SAFETY: 刚 get_raw 过（在表、类型 Channel）；boot 单线程。
        unsafe { (*p.as_ptr()).obj.as_channel_mut().unwrap().push(m) };
    };
    push_forged(h_b4a, berry_sched::MsgIntent {
        intent: berry_sched::INTENT_LATENCY_CRITICAL,
        hop: berry_sched::INTENT_HOP_MAX,
        acc_ns: 0,
    });
    push_forged(h_b4b, berry_sched::MsgIntent {
        intent: berry_sched::INTENT_LATENCY_CRITICAL,
        hop: 0,
        acc_ns: berry_sched::INTENT_CHAIN_BUDGET_NS + 1,
    });
    // handle 传递槽（spawn 单 usize 参装不下 12 个 handle）：boot 写入先于一切
    // 任务启动（单核屏蔽窗）。槽位：0=d1 1=m1 2=m2 3=a2 4=d3 5=m3 6=b4a
    // 7=b6 8=b4b 9=d5 10=l5 11=l6。
    {
        let slots = [h_d1, h_m1, h_m2, h_a2, h_d3, h_m3,
                     h_b4a, h_b6, h_b4b, h_d5, h_l5, h_l6];
        // SAFETY: boot 单线程写入，先于任何任务读。
        unsafe {
            for (i, &h) in slots.iter().enumerate() {
                *core::ptr::addr_of_mut!(INTENT_H).cast::<u32>().add(i) = h;
            }
        }
    }
    berry_sched::spawn_intent(task_intent_driver, 0, b"it_driver",
                              berry_sched::INTENT_INTERACTIVE);
    berry_sched::spawn_intent(task_intent_mid, 0, b"it_mid", berry_sched::INTENT_BACKGROUND);
    berry_sched::spawn_intent(task_intent_sink_a, 0, b"it_sinkA", berry_sched::INTENT_UTILITY);
    berry_sched::spawn_intent(task_intent_sink_b, 0, b"it_sinkB", berry_sched::INTENT_UTILITY);
    berry_sched::spawn_intent(task_intent_slow, 0, b"it_slow", berry_sched::INTENT_BACKGROUND);
    berry_sched::spawn(task_intent_probe, 0, b"it_probe");

    // ---- 4-4 fastpath/slowpath 分层验收（`IPC设计.md` §7）----
    // 专用点对点 bench 对（方法论语：量 cycle 别拿稳态矩阵当基线——console
    // 排队是噪声源）。fa_ping(16)/fa_pong(32) 各持一端 SEND|RECV 双权
    //（`mk_it_chan` 只授单端单权，不适用）。prio 16/32 > 矩阵/intent 全 0 →
    // bench 独占 CPU 至完成（ms 级；且此刻其余任务全 Ready 未睡 → SLEEPQ 只有
    // pong 短暂在队，PI 共享表粒度零外溢）。稳态每轮：pong 先睡 wait READABLE
    // → ping send = 检查链全过 fastpath + 直切（32>16）→ pong 醒 recv+回 send
    //（ping 尚 Ready 未睡 → miss 走 slowpath）→ pong 循环回 wait 阻塞 → 切回
    // ping → ping wait poll 即命中（reply 已在队）→ recv 验回显。每轮
    // hits=1/miss=1/direct=1；ping 收尾断言三计数器 + RT（CNTVCT 差均值，
    // 参考 cycle = ticks×1e9/CNTFRQ；TCG 先出量级、真机复测标注）打 `FAST ok`
    //（smoke 第 20 标记）后双双 exit。
    let mk_fast_chan = || -> (u32, u32) {
        let hs = syscall::bootstrap_table()
            .insert(KernelObj::Channel(
                ChannelEnd::try_unpaired(false).expect("main: 建 fa A 端")),
                RIGHT_SEND | RIGHT_RECV)
            .expect("main: fa A 端进内核侧表");
        let hr = syscall::bootstrap_table()
            .insert(KernelObj::Channel(
                ChannelEnd::try_unpaired(false).expect("main: 建 fa B 端")),
                RIGHT_SEND | RIGHT_RECV)
            .expect("main: fa B 端进内核侧表");
        let (ps, pr) = (
            syscall::bootstrap_table().get_raw(hs, ObjType::Channel, 0)
                .expect("main: 取 fa A ObjRef").0,
            syscall::bootstrap_table().get_raw(hr, ObjType::Channel, 0)
                .expect("main: 取 fa B ObjRef").0,
        );
        // SAFETY: 两端刚 insert + get_raw 过（在表、类型 Channel）——pair 完成互钉。
        unsafe { ChannelEnd::pair(ps, pr) };
        (hs, hr)
    };
    let (h_fa, h_fb) = mk_fast_chan();
    berry_sched::spawn_with(task_fast_ponger, h_fb as usize, b"fa_pong", 32);
    berry_sched::spawn_with(task_fast_pinger, h_fa as usize, b"fa_ping", 16);

    // ---- 4-5 前置：常驻内核服务私有表使能自证（spawn_with_tag + caller_table
    // EL1 tag≠0 分支，修 4-3b 共享表粒度的错捐级联——常驻服务须挂私有表）----
    // svc_tag 持 leak 私有表里的通道端 + 拿共享表真 handle（fa B 端，fa 任务
    // 不 close 恒有效）作负向判别样本：poll-only 不入 SLEEPQ，PI/intent 零纠缠。
    {
        let st: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let h_own = st
            .insert(KernelObj::Channel(
                ChannelEnd::try_unpaired(false).expect("main: 建 tag A 端")),
                RIGHT_SEND | RIGHT_RECV)
            .expect("main: tag A 端进私有表");
        let h_peer = syscall::bootstrap_table()
            .insert(KernelObj::Channel(
                ChannelEnd::try_unpaired(false).expect("main: 建 tag B 端")),
                RIGHT_SEND | RIGHT_RECV)
            .expect("main: tag B 端进内核侧表");
        let (pa, pb) = (
            st.get_raw(h_own, ObjType::Channel, 0).expect("main: 取 tag A ObjRef").0,
            syscall::bootstrap_table().get_raw(h_peer, ObjType::Channel, 0)
                .expect("main: 取 tag B ObjRef").0,
        );
        // SAFETY: 两端刚 insert + get_raw 过（在表、类型 Channel）——pair 完成互钉。
        unsafe { ChannelEnd::pair(pa, pb) };
        // arg 打包双 handle：低 32 = 自己表的端，高 32 = 共享表的 fa B 端。
        let packed = h_own as usize | ((h_fb as usize) << 32);
        berry_sched::spawn_with_tag(task_svc_tag, packed, b"svc_tag", 0,
                                    st as *mut HandleTable as usize);
    }

    // ---- 4-5b 验收（`IPC设计.md` Phase 4 拆步表 4-5 后半）：svcmgr（EL0）经
    // 真 syscall 全链拉起 echo 服务（用户态进程）——里程碑「服务管理器拉起
    // 一个服务」。svcmgr 自身 boot 手搭（spawner 同形）；echo 由 svcmgr 运行期
    // 创建：process_create → vmo_create/commit/write(内嵌模板) → vmar_map →
    // channel_create → thread_create → process_start(end1 迁 echo 表)。验收
    // 往返（send ECHO_REQ → wait READABLE → recv 验回显）打 `SVC ok`（smoke
    // 第 21 标记）、稳态每圈 'v'（每个 'v' = 一次实证往返）。echo 静默（无
    // console handle——boot 无法预知运行期建表的 handle 值；断链由 svcmgr
    // 侧标记缺失/watchdog 错杀断言兜底）。PI：两 EL0 各持私有表、全 prio 0
    // ——互为 donor/受捐的捐赠额恒 0，无级联面。----
    let up_svcmgr =
        user::UserProcess::build(user::user_svcmgr_code(), user::USER_MAGIC);
    let ht_svcmgr: &'static mut HandleTable =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
    // console 发端 = svcmgr 表**首插**（0x0001_0001）——入口 x0 传入（模板
    // 硬编码依赖，boot 断言拦表序漂移）。DUPLICATE 位（P3-1 dup 执法）：
    // svcmgr 是 console 的常驻 dup 源（dup(console, SEND|TRANSFER) 铸 gift
    // 转赠子进程——talker/spawn 面），缺位即 -EACCES 断赠链。
    let h_cu_svcmgr = ht_svcmgr
        .insert_ref(pu, RIGHT_SEND | RIGHT_TRANSFER | RIGHT_DUPLICATE)
        .expect("main: console 发端进 svcmgr 表");
    assert_eq!(
        h_cu_svcmgr, 0x0001_0001,
        "main: svcmgr 表 console 须首插 0x0001_0001（模板硬编码）"
    );

    // ---- G-eco 入机侧第二刀：rootfs 字节 → 只读 VMO 交 svcmgr（编译侧
    // G-eco-c 消费端的 seam：cpio/ELF 解析全在用户态，内核只交字节流对象）。
    // 传递 = 表内**第 2 插定值 0x0001_0002**——svcmgr 是 boot 手搭进程，x0
    // bootstrap 槽已被 console 发端占用（4-5b），走 4-2b ponger 哑 Event /
    // 4-5a console endU 同款「boot 直插 + 定值断言」惯例；缺席语义 = 表内
    // 无此 handle → 消费端查表 -EBADF 即「无 rootfs」降级（裸 run/smoke 零
    // 扰动）。rights 仅 READ——vmo_read/vmo_get_size 可用，map/write/dup
    // 放宽面拒（权限在 handle 不在对象）。数据面 = 第一刀的 ROOTFS static
    // 整段搬进标准匿名 VMO（create+commit+write 内核侧三连，页模型零新
    // 变体——物理不连续无碍，vmo_read 本就按页走 direct map）；搬运完原
    // 缓冲即释放（Owned 路 峰值 ≈ 2× rootfs；Borrowed 零新增——blob 留
    // 保留区即其归宿）。----
    // SAFETY: boot 单线程；take 取走后置 None（字节已移交 VMO，源缓冲释放）。
    // A1-3b 三态分派：Assembled（fw_cfg 多卷）boot 期已是 VMO，直交零拷贝；
    // 另两源走字节三连（rootfs_bytes_to_vmo，原路径逐字同）。
    let h_rootfs = unsafe { (*(&raw mut ROOTFS)).take() }.map(|buf| {
        let vmo = match buf {
            RootfsBuf::Assembled(v, _) => v,
            RootfsBuf::Borrowed(b) => rootfs_bytes_to_vmo(b),
            RootfsBuf::Owned(v) => {
                // Owned 先释放源缓冲再入表（峰值 ≈2× rootfs 的窗口收窄）。
                let vmo = rootfs_bytes_to_vmo(&v);
                drop(v);
                vmo
            }
        };
        ht_svcmgr
            .insert(handle::KernelObj::Vmo(vmo), handle::RIGHT_READ | handle::RIGHT_TRANSFER | handle::RIGHT_DUPLICATE)
            .expect("main: rootfs VMO 进 svcmgr 表")
    });
    // （A-2）rootfs 相位标记——endB2 插序断言用：rootfs 槽缺席 = 少一插。
    // rootfs VMO 的 DUPLICATE 位（P3-1）：svcmgr dup(H_ROOTFS, READ|TRANSFER)
    // 铸 gift 是 rootfs 相 spawn 链（hello/bsh/verify 族）的通用前缀，缺位
    // 即 -EACCES 断整链。
    let rootfs_present = h_rootfs.is_some();
    match h_rootfs {
        Some(h) => {
            assert_eq!(
                h, 0x0001_0002,
                "main: svcmgr 表 rootfs VMO 须第 2 插 0x0001_0002（编译侧硬编码）"
            );
            berry_hal_aarch64::uart_puts(b"ROOTFS vmo=");
            berry_hal_aarch64::uart_put_hex64(h as u64);
            berry_hal_aarch64::uart_puts(b"\n");
        }
        None => berry_hal_aarch64::uart_puts(b"ROOTFS vmo=none\n"),
    }

    // P5 A-2：bsh stdin 对端的 svcmgr 面（endB2）——console(1)/rootfs VMO(有则
    // 2) 之后插入。**带 rootfs = 第 3 插 0x0001_0003**（svcmgr 编译侧硬编码
    // 依赖——spawn bsh 时随 env 块 gift[1] 迁交，仅 rootfs 相消费故只对
    // rootfs 相定值）；裸跑 rootfs 槽缺席 = 第 2 插 0x0001_0002（无人读——
    // console 转发进 8 深队列灌满后丢弃计数，零扰动）。svcmgr 仅中转不自读；
    // RIGHTS_RECV 随迁移原样进 bsh 表（fd0 = libc d-3b 既有链）。此处
    // pair——两端 ObjRef 齐活（endK2 已在 console 表，互钉 retain）。
    let h_end_b2 = ht_svcmgr
        .insert(
            KernelObj::Channel(
                crate::channel::ChannelEnd::try_unpaired(true).expect("main: 建 bsh-stdin svcmgr 端"),
            ),
            handle::RIGHT_RECV | handle::RIGHT_TRANSFER,
        )
        .expect("main: bsh-stdin 端进 svcmgr 表");
    assert_eq!(
        h_end_b2,
        if rootfs_present { 0x0001_0003 } else { 0x0001_0002 },
        "main: svcmgr 表 endB2 插序（rootfs 相须 0x0001_0003——编译侧硬编码）"
    );
    let (pk2, pu2) = (
        ct.get_raw(h_end_k2, handle::ObjType::Channel, 0)
            .expect("main: 取 endK2 ObjRef")
            .0,
        ht_svcmgr
            .get_raw(h_end_b2, handle::ObjType::Channel, 0)
            .expect("main: 取 endB2 ObjRef")
            .0,
    );
    // SAFETY: 两端刚 insert + get_raw 过（在表、类型 Channel）——pair 完成互钉。
    unsafe { crate::channel::ChannelEnd::pair(pk2, pu2) };

    // ---- P6 A-2：virtio-mmio 物理窗口 VMO（用户态驱动地基第一刀）。QEMU
    // virt 板 virtio-mmio 整窗（HAL 板级常量：32 槽 × 0x200 = [0x0A00_0000,
    // 0x0A00_4000)——槽 31→0 倒序建总线、首个 -device 落最高槽，**设备落位
    // 随 -device 顺序漂移，消费端扫窗定位**；DTB 枚举随 v2 真机路径）包成
    // MMIO VMO 进 svcmgr 表——**仅 rootfs 相**（rootfs_present gate：裸相零
    // 扰动，缺席 = svcmgr 查表 -EBADF → eco 降级）**第 4 插定值 0x0001_0004**
    // （console 1 / rootfs VMO 2 / endB2 3 之后，boot assert 拦表序漂移——
    // svcmgr 编译侧硬编码同款惯例）。
    // rights = READ|WRITE|MAP：vmar_map 面恰 R|W + 映射权（3-2 门控）。
    // `create_mmio` 是 boot-only 构造——物理窗口是 boot 授的能力，无 syscall
    // 面（Zircon `zx_vmo_create_physical` 收紧版）；commit/read/write/decommit
    // 对它一律 -ENOTSUP（设备只能经映射 volatile 访问），map/unmap 照常。----
    if rootfs_present && serial_board {
        // Slot 4 is ABI, not proof of hardware. A rights-free event preserves
        // numbering but fails every VMO lookup; never lend an absent MMIO bus.
        let slot = ht_svcmgr.insert(handle::KernelObj::Event(crate::event::Event::new()), 0)
            .expect("main: reserve absent bus slot");
        assert_eq!(slot, 0x0001_0004);
    } else if rootfs_present {
        let vmo = vmo::Vmo::create_mmio(
            berry_hal_aarch64::VIRTIO_MMIO0_PA,
            berry_hal_aarch64::VIRTIO_MMIO_LEN,
        )
        .expect("main: mmio Vmo create");
        let h_mmio = ht_svcmgr
            .insert(
                handle::KernelObj::Vmo(vmo),
                handle::RIGHT_READ | handle::RIGHT_WRITE | handle::RIGHT_MAP,
            )
            .expect("main: mmio VMO 进 svcmgr 表");
        assert_eq!(
            h_mmio, 0x0001_0004,
            "main: svcmgr 表 mmio VMO 须第 4 插 0x0001_0004（编译侧硬编码）"
        );
        berry_hal_aarch64::uart_puts(b"VIRTIO vmo=");
        berry_hal_aarch64::uart_put_hex64(h_mmio as u64);
        berry_hal_aarch64::uart_puts(b"\n");
    }

    // ---- GUI-1（V-6 刀 2 后段挂账）：GOP framebuffer MMIO 窗授能 + 几何
    // info VMO。fb 窗包成 MMIO VMO（`create_mmio` boot-only——设计文档
    // 明文否掉 vmo_create_physical syscall 路线；ramfb 后备虽是普通 DRAM，
    // 按设备窗语义授能 = Device-nGnRnE 直写直达）进 svcmgr 表**第 5 插定值
    // 0x0001_0005**（console 1 / rootfs 2 / endB2 3 / virtio 4 之后，boot
    // assert 拦表序漂移——svcmgr 编译侧硬编码惯例）。几何五域走 40B 匿名
    // VMO（5×u64 LE）**第 6 插 0x0001_0006**——fb 窗 VMO 页取整丢信息、
    // size 反推不可行；svcmgr 转授 guifbd（info 走 gift[2]，fb 窗走
    // SpawnSpec mmio_vmo 面映固定 VA）。**EFI 路专属**（gop 缺席 = -kernel
    // 五跑/无显示 EFI 路零插表零扰动）。create_mmio 对齐/界拒 → 诊断行
    // 降级不 panic（boot 期无 panic 纪律），svcmgr 探测 -EBADF 即 eco 降级。
    // fb 段 buddy 双写风险不在此打点自证（handoff 已 move）：RamfbDxe fb
    // 是 AllocatePages 产物（非 Conventional，V-1b pass2 已 reserve），
    // 兜底证据 = guifbd 像素读回差分断言（`FBW ok` 缺失即 loud）。----
    // fbinfo 页句柄（第 6 插 0x0001_0006）——svcmgr 起立后刷第 11 域用（见 spawn 后）。
    let mut h_fbinfo: Option<u32> = None;
    if rootfs_present {
        if let Some((fb_pa, w, h, stride, fmt)) = gop_saved {
            // 幅 = ceil_page(stride×h)（实测 800×600×4 = 1,920,000B → 469 页）。
            let fb_bytes = (stride as u64) * (h as u64);
            let fb_len = ((fb_bytes + 0xFFF) / 0x1000) * 0x1000;
            // 开机双模式（契约 §2/设计 §1.4）：内核写过了这块缓冲（ktest 形自画或
            // 第 0 帧不在位的整屏清黑）——交付 fb VMO 前对缓冲段做一次 dcache
            // clean。内核经 phys_to_virt 以 Normal WB 写，guifbd 经 create_mmio 以
            // Device-nGnRnE 写同一物理页；QEMU 不建模缓存无感，真机是陈旧数据面
            //（缓存属性过渡钩手——映射属性单一化归 S7 真机面）。
            if fb_kernel_written {
                berry_hal_aarch64::cache_poc_clean(phys_to_virt(fb_pa as usize), fb_bytes as usize);
            }
            match vmo::Vmo::create_mmio(fb_pa as usize, fb_len as usize) {
                Ok(vmo) => {
                    let h_fb = ht_svcmgr
                        .insert(
                            handle::KernelObj::Vmo(vmo),
                            handle::RIGHT_READ | handle::RIGHT_WRITE | handle::RIGHT_MAP,
                        )
                        .expect("main: fb VMO 进 svcmgr 表");
                    assert_eq!(
                        h_fb, 0x0001_0005,
                        "main: svcmgr 表 fb VMO 须第 5 插 0x0001_0005（编译侧硬编码）"
                    );
                    // 几何 info VMO：一页 4096B（契约 §5，单源 berry_hofface::bootinfo）。
                    // 第 1 到 9 域现役（fb_pa/w/h/stride/fmt/gui 三态/hz/软面板两域，
                    // 72B——旧读者读前 72B 无扰动）；第 10 到 14 域本刀尾插（add-only
                    // 不重排）：10 = boot_face 原值 + 生产形旗/logo_drawn/fb_is_blt_only；
                    // 11 = 内核纪元末真值千分率 + 当前阶段号 + 内核画过条区；
                    // 12 = loader_log_len；13 = logo_rect 压四个 u16；14 = 保留零；
                    // 页内 512 起装载器日志（帽 2048，LF 行尾，有效长度见第 12 域）。
                    // svcmgr 的 GUIFBD_FBINFO_SNAP 与 guifbd 的读长须改成 4096。
                    let (panel_d7, panel_d8) = if serial_board { (0, 0) } else { panel_cfg_req() };
                    let mut info = [0u8; berry_hofface::bootinfo::PAGE];
                    use berry_hofface::bootinfo as bi;
                    bi::wr64(&mut info, bi::OFF_FB_PA, fb_pa);
                    bi::wr64(&mut info, bi::OFF_W, w as u64);
                    bi::wr64(&mut info, bi::OFF_H, h as u64);
                    bi::wr64(&mut info, bi::OFF_STRIDE, stride as u64);
                    bi::wr64(&mut info, bi::OFF_FMT, fmt as u64);
                    // 第 6 域三态（0 非 GUI / 1 GUI+splash / 2 GUI+verbose）——
                    // 2026-11-30 止血：此前紧跟的一行把它覆写成布尔，
                    // verbose 态到不了 guifbd（契约 §5）。
                    bi::wr64(&mut info, bi::OFF_GUI_MODE, gui_mode_val);
                    // 第 7 域 = 融合后生效帧率（与 boost 窗口同一数——guifbd 合成节拍对齐内核裁定）。
                    bi::wr64(&mut info, bi::OFF_HZ, gui_hz_eff as u64);
                    // 不变量（启动期钉板）：第 7 域与 boost 窗口是同一裁定——窗口旋钮值必须等于
                    // `frame_ns(gui_hz_eff) × 4 夹 [16,120] ms`。boost 块的门/融合律若被改动而
                    // 忘了同步这里，下面这行会在 fbinfo 建起的第一时间 loud（而不是 guifbd 按
                    // 错误节拍静默出帧）。
                    {
                        let want = berry_sched::wake_boost_window_for(1_000_000_000 / gui_hz_eff.max(1) as u64);
                        let got = berry_sched::wake_boost_window_ns();
                        debug_assert_eq!(want, got, "fbinfo hz / boost window desync");
                        if want != got {
                            berry_hal_aarch64::uart_puts(b"fbinfo hz / boost window DESYNC\n");
                        }
                    }
                    berry_hal_aarch64::uart_puts(b"fbinfo hz=");
                    berry_hal_aarch64::uart_put_dec(gui_hz_eff as u64);
                    berry_hal_aarch64::uart_puts(b"\n");
                    bi::wr64(&mut info, bi::OFF_PANEL_D7, panel_d7);
                    bi::wr64(&mut info, bi::OFF_PANEL_D8, panel_d8);
                    // 第 10 域：boot_face 原值 + 生产形旗（`noktest` 在席，PROD_FORM
                    // 已在本点之前置位）+ logo_drawn + fb_is_blt_only。
                    let flags = bi::flags_pack(v4.boot_face, prod_form(), v4.logo_drawn, v4.fb_is_blt_only)
                        | if !serial_board && berry_hal_aarch64::fwcfg::find_file("opt/berry/accel").is_some() {
                            bi::FLAG_ACCEL_HW
                        } else {
                            0
                        };
                    bi::wr64(&mut info, bi::OFF_FLAGS, flags);
                    // 第 11 域：内核纪元末真值（按缺省表取最近一条内核侧阶段的段末
                    // 千分率——此刻是 KERNEL_SCHED 432‰；svcmgr 起立后本域再刷一次
                    // 到 KERNEL_SVCMGR 440‰）+ 当前阶段号 + 内核画过条区（只有 ktest
                    // 形自画会置）。
                    let (permille, stage) = bootface::kernel_truth();
                    bi::wr64(
                        &mut info,
                        bi::OFF_KERNEL_TRUTH,
                        bi::truth_pack(permille as u32, stage as u32, fb_kernel_selfdraw),
                    );
                    // 第 12 域：装载器日志有效长度（门不过即 0）；日志本体拷进页内 +512。
                    let log_len = match v4.loader_log {
                        Some((pa, len)) => {
                            let src = phys_to_virt(pa as usize) as *const u8;
                            let n = (len as usize).min(bi::LOADER_LOG_CAP);
                            // SAFETY: loader_log_gate 已验 pa 页对齐、[pa, pa+len) 落
                            // [RAM_BASE, RAM_TOP)——高半直映 L2 全覆盖；boot 单线程、
                            // BerryBoot 写完才 br entry。整页读不越页（len ≤ 2048 ≤ 页）。
                            info[bi::OFF_LOADER_LOG..bi::OFF_LOADER_LOG + n]
                                .copy_from_slice(unsafe { core::slice::from_raw_parts(src, n) });
                            n as u64
                        }
                        None => 0,
                    };
                    bi::wr64(&mut info, bi::OFF_LOADER_LOG_LEN, log_len);
                    // 第 13 域：logo_rect 压四个 u16；第 14 域零（页已零初始化）。
                    bi::wr64(&mut info, bi::OFF_LOGO_RECT, bi::logo_rect_pack(v4.logo_rect));
                    let mut ivmo =
                        vmo::Vmo::create(4096).expect("main: fbinfo Vmo create");
                    ivmo.commit(mm::frames(), 0, 4096)
                        .expect("main: fbinfo Vmo commit");
                    ivmo.write(0, &info).expect("main: fbinfo Vmo write");
                    let h_info = ht_svcmgr
                        .insert(handle::KernelObj::Vmo(ivmo), handle::RIGHT_READ | handle::RIGHT_TRANSFER)
                        .expect("main: fbinfo VMO 进 svcmgr 表");
                    assert_eq!(
                        h_info, 0x0001_0006,
                        "main: svcmgr 表 fbinfo VMO 须第 6 插 0x0001_0006（编译侧硬编码）"
                    );
                    h_fbinfo = Some(h_info);
                    berry_hal_aarch64::uart_puts(b"FB vmo=0x10005 pages=");
                    berry_hal_aarch64::uart_put_dec(fb_len / 0x1000);
                    berry_hal_aarch64::uart_puts(b"\n");
                    // GUI-1 段②：console fan-out 双路上屏管道对。console 表
                    // endK_fb **第 5 插**（endK=1/哑 Event=2/RX Event=3/endK2=4
                    // 之后，定值断言惯例）；peer 落 svcmgr 表**第 7 插
                    // 0x0001_0007**（fb VMO 5/info 6 之后，随 env 块 extras[1]
                    // take 迁入 guifbd——libc `gift3_h()`）。console 持
                    // RIGHT_SEND（drain 循环 best-effort 转发：满则丢弃 +
                    // fb_drop 计数，不重试不阻塞保串口主路）；guifbd 只 recv
                    // 不回发 = 无回环风暴（**wait 数组不加第 5 项**——endK_fb
                    // READABLE 永不置位 = 死项，best-effort 发送也不需要
                    // WRITABLE 等待）。通道 opt-out（console/endK2 同款）：
                    // 显示转发不借出 intent。spawn arg 已满 → handle 走静态槽
                    // `FB_PIPE_H`（RX_EV_H/BSH_IN_H 惯例）。
                    let h_end_kfb = ct
                        .insert(
                            KernelObj::Channel(
                                crate::channel::ChannelEnd::try_unpaired(true)
                                    .expect("main: 建 fb-上屏 console 端"),
                            ),
                            handle::RIGHT_SEND,
                        )
                        .expect("main: fb-上屏 console 端进私有表");
                    assert_eq!(
                        h_end_kfb, 0x0001_0005,
                        "main: console 表 endK_fb 须第 5 插 0x0001_0005（console 读静态槽依赖）"
                    );
                    let h_end_bfb = ht_svcmgr
                        .insert(
                            KernelObj::Channel(
                                crate::channel::ChannelEnd::try_unpaired(true)
                                    .expect("main: 建 fb-上屏 guifbd 端"),
                            ),
                            handle::RIGHT_RECV | handle::RIGHT_TRANSFER,
                        )
                        .expect("main: fb-上屏 guifbd 端进 svcmgr 表");
                    assert_eq!(
                        h_end_bfb, 0x0001_0007,
                        "main: svcmgr 表 endB_fb 须第 7 插 0x0001_0007（编译侧硬编码）"
                    );
                    let (pkf, puf) = (
                        ct.get_raw(h_end_kfb, handle::ObjType::Channel, 0)
                            .expect("main: 取 endK_fb ObjRef")
                            .0,
                        ht_svcmgr
                            .get_raw(h_end_bfb, handle::ObjType::Channel, 0)
                            .expect("main: 取 endB_fb ObjRef")
                            .0,
                    );
                    // SAFETY: 两端刚 insert + get_raw 过（在表、类型 Channel）——
                    // pair 完成互钉（endK2/endB2 同款：两表异地、配对延到后
                    // 插入侧；boot 单线程，中间无人能发）。
                    unsafe { crate::channel::ChannelEnd::pair(pkf, puf) };
                    // SAFETY: boot 单线程写、先于 console 任务读（BSH_IN_H 口径）。
                    unsafe {
                        *core::ptr::addr_of_mut!(FB_PIPE_H) = h_end_kfb;
                    }
                }
                Err(_) => {
                    // 界检已过仍拒 = fb_pa 非页对齐（RamfbDxe AllocatePages
                    // 产物按页对齐，理论不可达）——降级 loud，FBW ok 缺失
                    // 由 smoke-image 兜底。
                    berry_hal_aarch64::uart_puts(b"FB vmo=fail pa=");
                    berry_hal_aarch64::uart_put_hex64(fb_pa);
                    berry_hal_aarch64::uart_puts(b"\n");
                }
            }
        }
    }

    // ---- v4 刀3（boot gifts 解耦 GOP）：压力 Event + 版本 VMO 迁出 fb 相。
    // rootfs 相无条件在表（无头 CLI 相的压力感知与版本校验不再随 fb 生死）。
    // 槽位相感知：h_fbinfo 在席（fb 槽 5-7 已落表）→ 8/9（原值零漂移）；
    // 否则紧随 mmio 第 4 插 = 5/6（svcmgr 侧 H_FB 探针同拍判相——槽 5 的
    // 类型即真值：fb VMO vs 压力 Event）。裸相（无 rootfs）仍缺席 =
    // -EBADF 降级（原惯例保真）。rights 与 retain 语义原样（0x54 note）。
    if rootfs_present {
        let (e_am2b, e_sysver) = if h_fbinfo.is_some() {
            (0x0001_0008, 0x0001_0009)
        } else {
            (0x0001_0005, 0x0001_0006)
        };
        let h_am2b_svc = ht_svcmgr
            .insert_ref(
                p_am2b,
                handle::RIGHT_SIGNAL | handle::RIGHT_DUPLICATE | handle::RIGHT_TRANSFER,
            )
            .expect("main: AM-2b 压力 Event dup 进 svcmgr 表");
        assert_eq!(
            h_am2b_svc, e_am2b,
            "main: svcmgr 表 AM-2b 压力 Event 相感知插位（fb 相 0x0001_0008 / 无 fb 相 0x0001_0005——v4 刀3 boot gifts 解耦）"
        );
        let h_sysver = ht_svcmgr
            .insert(
                handle::KernelObj::Vmo(
                    sysver::build_vmo().expect("main: version Vmo 装配（create/commit/write）"),
                ),
                handle::RIGHT_READ,
            )
            .expect("main: version VMO 进 svcmgr 表");
        assert_eq!(
            h_sysver, e_sysver,
            "main: svcmgr 表 version VMO 相感知插位（fb 相 0x0001_0009 / 无 fb 相 0x0001_0006——v4 刀3 boot gifts 解耦）"
        );
    }

    // A native desktop must never send keystrokes to an invisible shell. Give
    // only its launcher an independent receive endpoint; UART remains separate.
    let desktop_keys = native_desktop && h_fbinfo.is_some() && keyboard_hint as u32 != 0;
    if desktop_keys {
        let tx = ct.insert(KernelObj::Channel(crate::channel::ChannelEnd::try_unpaired(true)
            .expect("desktop key sender")), handle::RIGHT_SEND).expect("desktop key tx");
        let rx = ht_svcmgr.insert(KernelObj::Channel(crate::channel::ChannelEnd::try_unpaired(true)
            .expect("desktop key receiver")), handle::RIGHT_RECV | handle::RIGHT_TRANSFER | handle::RIGHT_DUPLICATE)
            .expect("desktop key rx");
        assert_eq!(rx, 0x0001_000a);
        let a = ct.get_raw(tx, handle::ObjType::Channel, 0).unwrap().0;
        let b = ht_svcmgr.get_raw(rx, handle::ObjType::Channel, 0).unwrap().0;
        // SAFETY: both freshly inserted channels are live and not yet published.
        unsafe { crate::channel::ChannelEnd::pair(a, b) };
        DESKTOP_KEY_TX.store(tx, core::sync::atomic::Ordering::Release);
        usb_console::publish(keyboard_hint);
    }

    // D3（G-eco-b）：svcmgr 是首个多页镜像（编译产物内嵌 echo/talker 平像），
    // data/stack 上移——sp 从 `stack_top` 取，不读单页常量。svcmgr 双崩刀
    // 件 1 起几何（2026-12-04 帽 176→192KiB 后的现值）：栈 4 页 [0x33000,0x37000) + 保护页 [0x32000,0x33000)
    // （sp0=0x37000 动态字段自动同步——user.rs `USER_STACK_PAGES` 注；下行
    // 溢出踩保护页 = 干净 D-abort 被杀，不再静默扎进 data 页腐化控制流）。
    // 06 号修窗件 1 后半：demo-face 门值经 x1 env 旗标随 spawn 递 svcmgr
    //（[`USER_ENV_DEMO_OFF`]——门关时 svcmgr 侧 talker/echo/echo2 演示链
    // 与 'v' 稳态环让位，06 号 §4-1 idle→~0% 的 svcmgr 半边闭合；ON 态
    // env=0 逐字零漂移）。开机双模式 §9：bit 1 = USER_ENV_PROD_FORM（`noktest`
    // 在席——生产形；svcmgr 侧同值镜像门控 gfxdemo/走查/app 批）。CLI/GUI 分离：
    // bit 2 = USER_ENV_GUI_OFF（rootfs 内 `etc/boot-params.toml` 第四键
    // `gui = false`——帧缓存在席也不拉 GUI 服务；键缺席位不置 = 逐字零漂移）。
    // 调度域遗漏审计 S27：bit 3 = USER_ENV_IT_WAIT（`opt/berry/itwait` 在位）。
    // Keep the AHCI capability separate from the absent virtio window. Only
    // the production data service receives a mapping. x1[63:32] carries its
    // actual handle, independent of framebuffer and keyboard slot counts.
    let mut storage = 0usize;
    if prod_form() && rootfs_present && (shell_image || native_desktop)
        && berry_hal_aarch64::high_mmio()
        && keyboard_hint as u32 == 0x8a80_0000
    {
        if let Some(base) = native_storage::controller() {
            if let Ok(device) = vmo::Vmo::create_mmio(base, 4096) {
                if let Ok(h) = ht_svcmgr.insert(handle::KernelObj::Vmo(device),
                        handle::RIGHT_READ | handle::RIGHT_WRITE | handle::RIGHT_MAP) {
                    storage = (h as usize) << 32;
                    berry_hal_aarch64::uart_puts(b"storage: AHCI port 1 present\n");
                }
            }
        }
    }
    let svcmgr_env = storage | (if desktop_keys { 1 << 4 } else { 0 })
        | (if demo_face { 0 } else { USER_ENV_DEMO_OFF })
        | (if prod_form() { USER_ENV_PROD_FORM } else { 0 })
        | (if (serial_board && !native_desktop) || bootparams::gui_off() { USER_ENV_GUI_OFF } else { 0 })
        | (if it_wait { USER_ENV_IT_WAIT } else { 0 });
    berry_sched::spawn_user_env(
        user::USER_CODE_VA,
        h_cu_svcmgr as usize,
        svcmgr_env,
        up_svcmgr.stack_top,
        b"user_svcmgr",
        up_svcmgr.ttbr0_pa,
        up_svcmgr.asid,
        ht_svcmgr as *mut HandleTable as usize,
    );
    // 开机事件环里程碑 KERNEL_SVCMGR（契约 §6.1：svcmgr 起立后——spawn 即
    // 起立，IRQ 仍屏蔽、svcmgr 尚未跑）；fbinfo 页第 11 域同时刷到本阶段
    // 的段末千分率（页已建好插在第 6 插，guifbd 要到 svcmgr 起来后才读得到）。
    bootface::post(berry_telface::STAGE_KERNEL_SVCMGR, 0);
    if let Some(h_info) = h_fbinfo {
        use berry_hofface::bootinfo as bi;
        let (permille, stage) = bootface::kernel_truth();
        let mut cell = [0u8; 8];
        bi::wr64(&mut cell, 0, bi::truth_pack(permille as u32, stage as u32, fb_kernel_selfdraw));
        // SAFETY: h_info 是本函数插进 svcmgr 表的第 6 插（定值断言已过），类型 Vmo
        //（get_raw 三门控复核）；boot 单线程窗、svcmgr 尚未运行——无并发写者。句柄
        // 只带 READ|TRANSFER（用户面只读），内核自身经 as_vmo_mut 刷新是内核内操作。
        if let Ok((o, _)) = ht_svcmgr.get_raw(h_info, ObjType::Vmo, handle::RIGHT_READ) {
            if let Some(v) = unsafe { &mut *o.as_ptr() }.obj.as_vmo_mut() {
                let _ = v.write(bi::OFF_KERNEL_TRUTH, &cell);
            }
        }
    }
    // X-3c-1：svcmgr pager 任务（exec demand 装载收货面）——共享同
    // ttbr0/asid/句柄表：寄存表即 svcmgr .bss 静态（PAGER_REQS），零 IPC。
    // 入口/栈顶 = svcmgr link-user.ld 钉位（.pager_entry@0x34000 /
    // .pager_stack 顶 0x35000——**同值双改**；CP-08 扩容自 0x1E000/
    // 0x20000 上移，2026-11-29 再上移 16KiB，2026-12-04 三度上移 16KiB，2026-12 四度上移 16KiB（HEAD 即链接不过），D3 帽
    // 208KiB = user.rs `USER_CODE_MAX` 同步）；
    // x0=0（pager 无 console 面，入口不读参数）。boot 即在（svcmgr
    // _start 装钩子前空转小睡，无害）。
    berry_sched::spawn_user(0x34_000, 0, 0x35_000, b"user_svcmgr_pager",
                          up_svcmgr.ttbr0_pa, up_svcmgr.asid,
                          ht_svcmgr as *mut HandleTable as usize);

    // ---- 4-6 B 半（AI 最小演示，`docs/4-6出口演示设计草案-v1.0.md` B 半管线）：
    // 遥测 dump（`tele:` 行）→ host 侧 advisor.py（`tools/`，工具非关卡）规则
    // 出建议 → 构建期回填注入表（演示级通道，v3 policy_bind 随 ADR #21 实验
    // 轨道再立运行时协议）→ 内核执法活证（越界 +200 被 clamp 到 ±64——apply/
    // weight_of 双点既有包络、热路径零改动，probe 读在队字段做机器断言）+
    // F9① 开销不变量最小兑现（bind 前后 bench RT 同量级，容差 2x——TCG 噪声
    // 界，-icount 精确版/真机 p99 随 FAST 线留 G 卡复测）。三张 leak 表：
    // tag_D（ai_demo 私有——睡 Event 等用户位，无 channel 受捐面）、tag_P
    //（bench 对两轮共用、bind 合法项 key）、tag_pr（probe 私有——**长命睡眠
    // 内核任务不睡共享表**，4-5 纪律：pi 窗错捐 eff 32 冻结随行、严格优先反
    // 噬 prio-0 轮转、probe 唤醒周期反把 demo 轮次推过自身重试预算，本步
    // bisect 实踩；表内仅 E_rel 一个 Event、无 channel 端点 → 零受捐面）。----
    let ht_ai: &'static mut HandleTable =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
    let ht_ab: &'static mut HandleTable =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
    // bench 通道对（fa 同款：双端各 SEND|RECV，两轮复用——每轮 send/recv 严格
    // 配对，轮末两队列必空回原始态）。
    let h_ab_a = ht_ab
        .insert(KernelObj::Channel(
            ChannelEnd::try_unpaired(false).expect("main: 建 ai A 端")),
            RIGHT_SEND | RIGHT_RECV)
        .expect("main: ai A 端进 bench 表");
    let h_ab_b = ht_ab
        .insert(KernelObj::Channel(
            ChannelEnd::try_unpaired(false).expect("main: 建 ai B 端")),
            RIGHT_SEND | RIGHT_RECV)
        .expect("main: ai B 端进 bench 表");
    let (pab_a, pab_b) = (
        ht_ab.get_raw(h_ab_a, ObjType::Channel, 0).expect("main: 取 ai A ObjRef").0,
        ht_ab.get_raw(h_ab_b, ObjType::Channel, 0).expect("main: 取 ai B ObjRef").0,
    );
    // SAFETY: 两端刚 insert + get_raw 过（在表、类型 Channel）——pair 完成互钉。
    unsafe { ChannelEnd::pair(pab_a, pab_b) };
    // E_done（bench 完成事件）：demo 表原件（等 1<<34）+ bench 表 insert_ref
    //（pinger 收尾 signal 用——跨表同一 ObjRef，匹配键互通）。
    let h_done_d = ht_ai
        .insert(KernelObj::Event(crate::event::Event::new()), handle::RIGHT_SIGNAL)
        .expect("main: E_done 进 demo 表");
    let p_done = ht_ai
        .get_raw(h_done_d, ObjType::Event, 0)
        .expect("main: 取 E_done ObjRef").0;
    let h_done_p = ht_ab
        .insert_ref(p_done, handle::RIGHT_SIGNAL)
        .expect("main: E_done 落 bench 表");
    // E_rel（probe 放行事件）：demo 表原件（等 1<<36）+ probe 私有表
    // insert_ref（probe signal 用——跨表同一 ObjRef，匹配键互通）。
    let h_rel_d = ht_ai
        .insert(KernelObj::Event(crate::event::Event::new()), handle::RIGHT_SIGNAL)
        .expect("main: E_rel 进 demo 表");
    let p_rel = ht_ai
        .get_raw(h_rel_d, ObjType::Event, 0)
        .expect("main: 取 E_rel ObjRef").0;
    let ht_pr: &'static mut HandleTable =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
    let h_rel_p = ht_pr
        .insert_ref(p_rel, handle::RIGHT_SIGNAL)
        .expect("main: E_rel 落 probe 表");
    // demo 上下文（spawn arg 单指针携带；tag 值是运行期表指针，注入表只能
    // 运行期构造——key 编译期不可知）。
    let ai_ctx: &'static AiDemoCtx =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(AiDemoCtx {
            h_done: h_done_d,
            h_rel: h_rel_d,
            h_ping_arg: h_ab_a as usize | (h_done_p as usize) << 32,
            h_pong_arg: h_ab_b as usize,
            tag_p: ht_ab as *mut HandleTable as usize,
            tag_d: ht_ai as *mut HandleTable as usize,
        }));
    // S5C 探针的 g1/g2 验证模式（arm_slice 收紧刀补审 2026-11-24）下不启动
    // 这一对：本探针测调度时序收益，对负载敏感（上方 rwake 段注的 rt2 容差
    // 判例同源）。g1/g2 是手动定标模式不进 smoke，缺省模式照常启动。
    //（ai_probe 的在队 eff 断言不再依赖时序——见 [`task_ai_probe`] 的自刷段。）
    if S5C_MODE.load(core::sync::atomic::Ordering::Relaxed) == S5C_MODE_DEF {
        AI_DEMO_ON.store(true, core::sync::atomic::Ordering::Relaxed);
        berry_sched::spawn_with_tag(task_ai_demo, ai_ctx as *const AiDemoCtx as usize,
                                    b"ai_demo", 0, ht_ai as *mut HandleTable as usize);
        berry_sched::spawn_with_tag(task_ai_probe, h_rel_p as usize, b"ai_probe", 0,
                                    ht_pr as *mut HandleTable as usize);
    }

    // ---- R-1（docs/基准与压力测试设计-v1.0.md §10）：rt_probe 门控 spawn ----
    // 设计只写了「不进 smoke」（公约 7：~34s 采样循环 vs boot 开销 >5s /
    // smoke 总时长劣化 >10% 界），未定稿门控机制——smoke 与 bench-rt 同一
    // 内核 ELF，无条件 spawn = 每次常规 boot 白付 34s。以 **fw_cfg 具名项**
    // 闭合：`-fw_cfg name=opt/berry/rt,string=1`（bench.py --rt 专递）在位
    // 才 spawn——缺席 = run/smoke 零扰动（rootfs 探测 find_file 同款先例，
    // main.rs 头段）；EFI 路无 fw_cfg 具名文件 → smoke-image 亦天然缺席。
    // 位置约束：sched::init 后（spawn 前置）+ enable_irq 前（boot DAIF
    // 屏蔽窗内 spawn，全体先例共同约束）；find_file 的 MMIO 读与 rootfs
    // 探测同窗同款、微秒级。
    if berry_hal_aarch64::fwcfg::find_file(RT_PROBE_NAME).is_some() {
        let ht_rt: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        // 表内仅一个哑 Event（ai_probe 表同形）：纯用户位等待 →
        // pi::donor_edge 返 None（零受捐，公约 3 判据②）+ 私有表（无跨表
        // 错捐面）。arg = ObjRef 地址（wait_obj 匹配键——无人 signal 它，
        // 唯一醒因 Timeout）。表/Event 有意泄漏（有界、boot 生命周期——
        // 内核任务 pinned==0 退出钩子直通不 drain，4-6 坑退出版）。
        let h_rt = ht_rt
            .insert(KernelObj::Event(crate::event::Event::new()), handle::RIGHT_SIGNAL)
            .expect("main: rt 哑 Event 进 rt 表");
        let p_rt = ht_rt
            .get_raw(h_rt, ObjType::Event, 0)
            .expect("main: 取 rt ObjRef")
            .0;
        // prio 8：全体常驻（矩阵/console/watchdog/EL0 用户）之上、瞬态 boot
        // bench 对（fa/ai ping=16 / pong=32）之下——「被饿本身就是待测的调度
        // 延迟」（设计 §10）。落地实录（首跑实踩）：设计原文 prio 24 会以
        // 24>16 抢占 ai_ping 的 IPC 往返测量窗，一次 rt 醒来（双切换 + PI
        // 重推 ≈360k 周期）就把 AIDEMO 的 rt2 顶到 rt1×4，撞容差 2x 断言
        // panic（boot 死 = RT ok 永缺失）。8 结构性排除该类干扰（对 16/32
        // 永让位——测不到它们，也污染不到它们）；稳态（bench-rt boot 无
        // 0..24 之间任务）唤醒测量与 24 恒等。
        berry_sched::spawn_with_tag(task_rt_probe, p_rt.as_ptr() as usize, b"rt_probe", 8,
                                    ht_rt as *mut HandleTable as usize);
    }

    // ---- CP-06（docs/调度彻底计划-v1.2.md §4.1·首份 A/B 数据面）：loadgen
    //      门控 spawn（配置早读在 timer::init 前；探针体在 task_rt_probe 后）----
    // 三类受控工作负载（interactive/utility/burst：N 任务 × M ms 级 CPU
    // burst）+ 每任务唤醒→运行延迟采样；报告消费面 =
    // research/调度彻底计划/13-首份AB报告-loadgen.md。门控同 rt 块形：
    // fw_cfg `opt/berry/loadgen` 在位才 spawn（LG_ARMED = 早读解析成功的
    // 自证），缺席 = run/smoke 零扰动，EFI 路天然缺席；位置约束同 rt 块：
    // sched::init 后 + boot DAIF 屏蔽窗内（enable_irq 前）。
    if LG_ARMED.load(core::sync::atomic::Ordering::Relaxed) {
        let band = LG_BAND_ARM.load(core::sync::atomic::Ordering::Relaxed);
        let ht_lg: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        // 家族表：master + 4 sleeper 各一枚哑 Event（纯用户位等待 → PI 零
        // 受捐 + 私有表零跨表错捐面；burst 无等待面不配）。永不 signal——
        // 唯一醒因 Timeout（rt 块同形）。
        let mut evs = [0usize; 5];
        for (i, slot) in evs.iter_mut().enumerate() {
            let h = ht_lg
                .insert(KernelObj::Event(crate::event::Event::new()), handle::RIGHT_SIGNAL)
                .expect("main: loadgen 哑 Event 进表");
            let p = ht_lg
                .get_raw(h, ObjType::Event, 0)
                .expect("main: 取 loadgen ObjRef")
                .0;
            *slot = p.as_ptr() as usize;
            if i > 0 {
                LG_SLEEP_EV[i - 1].store(*slot, core::sync::atomic::Ordering::Relaxed);
            }
        }
        // master prio 8（rt_probe 同档：全体常驻之上、瞬态 boot bench 对
        // 之下）；载荷全 prio 0——「被延迟本身就是待测的调度延迟」（§10）。
        berry_sched::spawn_with_tag(task_lg_master, evs[0], b"lg_master", 8,
                                    ht_lg as *mut HandleTable as usize);
        // b 臂分派：b≥1 = sleeper 走 spawn_intent（intent→band 分派面，
        // [band] 行自证）；b=0 = plain spawn（缺省 UNSPECIFIED：无带、无
        // slack 资格——臂间同代码路径，差只在 intent 声明面，A/B 可归因）。
        // b=2 追加：过载源 lg_bu 落 BACKGROUND 带（四带全开轴——BG 带
        // quantum 40ms/权重 1..64/latency 250ms 对过载源的执法面；b<2 时
        // 两臂同形 UNSPECIFIED——13/14 号口径保真）。
        if band >= 1 {
            berry_sched::spawn_intent(task_lg_slp, 0, b"lg_ia0",
                                      berry_sched::INTENT_INTERACTIVE);
            berry_sched::spawn_intent(task_lg_slp, 1, b"lg_ia1",
                                      berry_sched::INTENT_INTERACTIVE);
            berry_sched::spawn_intent(task_lg_slp, 2, b"lg_ut0",
                                      berry_sched::INTENT_UTILITY);
            berry_sched::spawn_intent(task_lg_slp, 3, b"lg_ut1",
                                      berry_sched::INTENT_UTILITY);
        } else {
            berry_sched::spawn(task_lg_slp, 0, b"lg_ia0");
            berry_sched::spawn(task_lg_slp, 1, b"lg_ia1");
            berry_sched::spawn(task_lg_slp, 2, b"lg_ut0");
            berry_sched::spawn(task_lg_slp, 3, b"lg_ut1");
        }
        if band == 2 {
            berry_sched::spawn_intent(task_lg_bu, 0, b"lg_bu0",
                                      berry_sched::INTENT_BACKGROUND);
            berry_sched::spawn_intent(task_lg_bu, 0, b"lg_bu1",
                                      berry_sched::INTENT_BACKGROUND);
        } else {
            berry_sched::spawn(task_lg_bu, 0, b"lg_bu0");
            berry_sched::spawn(task_lg_bu, 0, b"lg_bu1");
        }
        // 门控自证行（SOAK gate on 同款）：行在 ⟺ 载荷已 spawn + 配置生效。
        berry_hal_aarch64::uart_puts(b"LOADGEN gate on s=");
        berry_hal_aarch64::uart_put_dec(LG_SLACK_NS.load(core::sync::atomic::Ordering::Relaxed));
        berry_hal_aarch64::uart_puts(b" b=");
        berry_hal_aarch64::uart_put_dec(band as u64);
        berry_hal_aarch64::uart_puts(b" slice_hz=");
        berry_hal_aarch64::uart_put_dec(LG_SLICE_HZ);
        berry_hal_aarch64::uart_puts(b"\n");
    }

    // ---- CP-14 修订项（06 号 §1·02 号 §③ G 卡收编）：PI 三任务链延迟探针
    //      spawn（配置早读在 timer::init 前；报告 = research/调度彻底计划/
    //      17-PI三任务链延迟.md）----
    // 服务链形三任务 + 干扰者，全真 SVC：pl_hi(32) wait_one(endA_c:READABLE)
    // 等回复（donor）；pl_mid(16) 持 endA_s:SEND + endB_c:RECV——等原料时是
    // donor、持回复端时是受捐者（两跳链的中继）；pl_low(0) 持 endB_s:SEND
    //（「锁」= 原料供给权；thread_sleep 模拟 CS 周期 = 每轮绝对锚）；
    // pl_inf(8) 长自旋干扰者（无 PI 时低优持有者被其压后 = 无界反转的
    // 反例源）。三私有表分隔 = 链两跳精确（共表会被粗粒度喷洒成单跳）。
    // 测量 = pl_hi 每轮 t_req（入 wait 前）→ t_grant（收到回复）的全程
    // 延迟；界门 = period + 6×slice（忙核唤醒粒度 1 slice + 三跳调度余
    // 量，02 号 §⑤「PI 链式有界」的数据面）。门控同 rt 块形：缺席 =
    // run/smoke 零扰动，EFI 路天然缺席。
    if PILAT_ARMED.load(core::sync::atomic::Ordering::Relaxed) {
        let ht_hi: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let ht_mid: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let ht_low: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let h_a_c = ht_hi
            .insert(KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("main: 建 endA_c")),
                    RIGHT_RECV)
            .expect("main: endA_c 进 hi 表");
        let h_a_s = ht_mid
            .insert(KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("main: 建 endA_s")),
                    RIGHT_SEND)
            .expect("main: endA_s 进 mid 表");
        let h_b_c = ht_mid
            .insert(KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("main: 建 endB_c")),
                    RIGHT_RECV)
            .expect("main: endB_c 进 mid 表");
        let h_b_s = ht_low
            .insert(KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("main: 建 endB_s")),
                    RIGHT_SEND)
            .expect("main: endB_s 进 low 表");
        let (p_a_c, p_a_s) = (
            ht_hi.get_raw(h_a_c, ObjType::Channel, 0).expect("main: 取 endA_c").0,
            ht_mid.get_raw(h_a_s, ObjType::Channel, 0).expect("main: 取 endA_s").0,
        );
        // SAFETY: 两端刚 insert + get_raw 过（在表、类型 Channel）——pair 互钉。
        unsafe { ChannelEnd::pair(p_a_c, p_a_s) };
        let (p_b_c, p_b_s) = (
            ht_mid.get_raw(h_b_c, ObjType::Channel, 0).expect("main: 取 endB_c").0,
            ht_low.get_raw(h_b_s, ObjType::Channel, 0).expect("main: 取 endB_s").0,
        );
        // SAFETY: 同上。
        unsafe { ChannelEnd::pair(p_b_c, p_b_s) };
        // spawn 序无关（四任务 prio 互异，出选序由 eff 决定）；arg 打包
        //（spawn 单 usize 参）：hi = h_a_c；mid = (h_a_s << 32) | h_b_c；
        // low = h_b_s；inf = 0。
        berry_sched::spawn_with_tag(task_pilat_low, h_b_s as usize, b"pl_low", 0,
                                    ht_low as *mut HandleTable as usize);
        berry_sched::spawn_with_tag(task_pilat_mid,
                                    ((h_a_s as usize) << 32) | h_b_c as usize,
                                    b"pl_mid", 16, ht_mid as *mut HandleTable as usize);
        berry_sched::spawn_with(task_pilat_inf, 0, b"pl_inf", 8);
        berry_sched::spawn_with_tag(task_pilat_hi, h_a_c as usize, b"pl_hi", 32,
                                    ht_hi as *mut HandleTable as usize);
        // 门控自证行（SOAK gate on 同款）：行在 ⟺ 四任务已 spawn + 档已生效。
        berry_hal_aarch64::uart_puts(b"PILAT gate on rounds=");
        berry_hal_aarch64::uart_put_dec(PILAT_ROUNDS as u64);
        berry_hal_aarch64::uart_puts(b" period_ms=");
        berry_hal_aarch64::uart_put_dec(PILAT_PERIOD_MS);
        berry_hal_aarch64::uart_puts(b" slice_hz=");
        berry_hal_aarch64::uart_put_dec(PILAT_SLICE_HZ);
        berry_hal_aarch64::uart_puts(b"\n");
    }

    // ---- 04 号审计附记一（2026-11-17）：S5-c deadline 解冻端到端复活链探针
    //      spawn（配置早读在 timer::init 前；探针体在 pilat 任务体区后）----
    // 被证链：deadline 任务预算燃尽 → Fair::tick 置 HELD_THROTTLE → 周期到
    // → 生产出选面（Fair::pick_next_filtered 头部，2026-11-17 双写修复起）
    // lazy_unthrottle_deadlines 解冻 → 复活续跑。ktest DL-B1/B2/B3 直调面
    // 只证函数体（ktest 在 sched::init 前跑、无真调度循环），且现行生产载荷
    // 零 deadline 任务（user/ 与 kernel/bins/ 无 SA_FLAG_POLICY 消费者）——
    // 端到端证据只此一具。门控同 pilat 形：fw_cfg `opt/berry/s5cprobe` 在位
    // 才 spawn，缺席 = run/smoke 零扰动，EFI 路天然缺席。
    // g2 验证模式（arm_slice 收紧刀补审 2026-11-24）：不 spawn s5c_dl/s5c_fair，
    // 改 spawn 两自旋者（prio 0——保证核不停泊、环上恒有不等于 cur 的可选
    // 者）与被量睡眠者（prio 8，被量对象）；三任务都先宽限睡。
    if S5C_ARMED.load(core::sync::atomic::Ordering::Relaxed)
        && S5C_MODE.load(core::sync::atomic::Ordering::Relaxed) == S5C_MODE_G2
    {
        berry_sched::spawn_with(task_s5c_g2_spin, 0, b"s5c_g2f", 0);
        berry_sched::spawn_with(task_s5c_g2_spin, 1, b"s5c_g2g", 0);
        berry_sched::spawn_with(task_s5c_g2s, 0, b"s5c_g2s", 8);
        // 门控自证行（PILAT gate on 同款）：行在 ⟺ 三任务已 spawn。
        berry_hal_aarch64::uart_puts(b"S5C gate on mode=g2\n");
    }
    // g1 验证模式在同一门内加注三个注入者（见下方 spawn 与 task_s5c_inj
    // 注）；缺省形态与 g1 都走本块的 dl/fair spawn。
    if S5C_ARMED.load(core::sync::atomic::Ordering::Relaxed) {
        // s5c_dl 先 spawn（prio = PRIO_DEADLINE——**必须入环前就是 deadline**：
        // DL_ON_RING 账本在 link_back 时刻按 is_deadline 计数（runqueue.rs
        // 结构原语层），在途改档 fair→deadline 不重入环则账本恒 0 →
        // lazy_unthrottle 的 dl_on_ring()==0 早退门常闭 → 解冻永不发生
        // （探针首版即栽此坑：fair prio 8 入环+宽限后改档，跑出
        // S5C-DLP FAIL dl-frozen iters=71088。生产无此形态——唯一 deadline
        // 入口 apply_sched_attr_to_task 在 spawn 期、enqueue 前落字段）。
        // 宽限窗内预算三字段为缺省（threshold=0 → 不受预算执法；
        // duration_hint_ns=0 → 不触解冻面），任务体首拍即睡无影响；
        // 醒后 klock 窗内补齐 vdeadline/period/budget 三件（见任务体注）。
        // s5c_fair 看门狗 prio 0（dl 冻死时垄断在跑的观察者——dl 自己无法
        // 自报 FAIL）。
        berry_sched::spawn_with(task_s5c_dl, 0, b"s5c_dl", berry_sched::PRIO_DEADLINE);
        berry_sched::spawn_with(task_s5c_fair, 0, b"s5c_fair", 0);
        // g1 验证模式的三个注入者（arm_slice 收紧刀补审 2026-11-24）：i0
        // prio 0（不高于任何 cur，到期不进 try_preempt 的切换支）、i1/i2
        // prio 8（低于 dl 的 1000、高于陪跑 0——到期不把 dl 抢下）；arg =
        // 注入者序号；dl 先于它们入环（注入者读的是环上 s5c_dl 的 vdeadline）。
        if S5C_MODE.load(core::sync::atomic::Ordering::Relaxed) == S5C_MODE_G1 {
            berry_sched::spawn_with(task_s5c_inj, 0, b"s5c_i0", 0);
            berry_sched::spawn_with(task_s5c_inj, 1, b"s5c_i1", 8);
            berry_sched::spawn_with(task_s5c_inj, 2, b"s5c_i2", 8);
        }
        // 门控自证行（PILAT gate on 同款）：行在 ⟺ 两任务已 spawn + 档已生效。
        berry_hal_aarch64::uart_puts(b"S5C gate on period_ms=");
        berry_hal_aarch64::uart_put_dec(S5C_PERIOD_MS);
        berry_hal_aarch64::uart_puts(b" budget_ms=");
        berry_hal_aarch64::uart_put_dec(S5C_BUDGET_MS);
        berry_hal_aarch64::uart_puts(b"\n");
        if S5C_MODE.load(core::sync::atomic::Ordering::Relaxed) == S5C_MODE_G1 {
            // g1 自证行：行在 ⟺ 三注入者已 spawn；off = budget 的一半（周期）。
            berry_hal_aarch64::uart_puts(b"S5C g1 on guard=");
            berry_hal_aarch64::uart_put_dec(S5C_G1_GUARD);
            berry_hal_aarch64::uart_puts(b" guard0=");
            berry_hal_aarch64::uart_put_dec(S5C_G1_GUARD0);
            berry_hal_aarch64::uart_puts(b" off=");
            berry_hal_aarch64::uart_put_dec(S5C_BUDGET_MS * berry_hal_aarch64::timer::cntfrq() / 1000 / 2);
            berry_hal_aarch64::uart_puts(b"\n");
        }
    }

    // ---- G3-4（docs/G3全抢占实施设计草案-v1.0.md §4）：bench-lat IPC 路门控 spawn ----
    // wake→run 段补盲（草案 §4 暂名 bench-lat）两路之一：IPC send 路 =
    // **内核任务对**（侦察定谳：SGI 路须 EL0 用户对——place() 内核任务恒
    // CPU0 + CPU1 出选 = user_only 臂（pinned!=0），内核对跨核架构堵死；
    // IPC 路同核，内核对零 SVC 噪声、rt_probe 确定性同款）。waker 经
    // `wake_matching` 直驱（IPC send 尾的唤醒面本体——send 路在 wake 前的
    // 拷贝/入队机件不在被测的 wake→run 段内，直驱 = 段的隔离测量）。
    // 门控同 rt_probe 形：fw_cfg `opt/berry/lat`（bench.py --lat 专递）在位
    // 才 spawn，缺席 = run/smoke 零扰动；EFI 路天然缺席。
    if berry_hal_aarch64::fwcfg::find_file(LAT_PROBE_NAME).is_some() {
        let ht_lat: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        // 表内仅一个握手 Event（rt_probe 表同形：私有表零跨表错捐面；
        // Event 态无人读写——纯地址作 wait_obj 匹配键 + LAT_EV_BIT 按位唤醒）。
        let h_lat = ht_lat
            .insert(KernelObj::Event(crate::event::Event::new()), handle::RIGHT_SIGNAL)
            .expect("main: lat 握手 Event 进 lat 表");
        let p_lat = ht_lat
            .get_raw(h_lat, ObjType::Event, 0)
            .expect("main: 取 lat ObjRef")
            .0;
        // sleeper 先 spawn（prio 8 先被 pick → 先睡下，waker 首轮间隔睡前
        // 必已在队）；waker prio 0——P-B 直切面（G3-2 段①）恰由 8>0 触发，
        // 每轮 wake_matching 后 sleeper 即时抢占续行 = 被测路径本体。
        berry_sched::spawn_with_tag(task_lat_slp, p_lat.as_ptr() as usize, b"lat_slp", 8,
                                    ht_lat as *mut HandleTable as usize);
        berry_sched::spawn_with_tag(task_lat_wak, p_lat.as_ptr() as usize, b"lat_wak", 0,
                                    ht_lat as *mut HandleTable as usize);
    }

    // ---- S-1（docs/基准与压力测试设计-v1.0.md §11）：soakmon 门控 spawn ----
    // 设计只写了「不进 CI 主线（小时级），周跑或手跑」，未定稿门控机制——
    // 但 soakmon **常驻不退出**（比 rt_probe 一次性采样更强）：无门控 = 每次
    // 常规 boot 永久多一个任务（runqueue/PI 图节点 + 私有表/Event 泄漏 +
    // 每 60s vct 一次 prio-8 抢占唤醒），稳态组成被永久改变 + 交互
    // boot 串口每 ~60-120s wall（机型 CNTVCT 速率相关）冒一行——R-1「不进
    // smoke 需要机制不是自律」先例直接继承：`-fw_cfg name=opt/berry/soak,
    // string=1`（soak.sh 专递，与 rootfs 具名项并存——fw_cfg FILE_DIR 多项
    // 按名走查）在位才 spawn；缺席 = run/run-rootfs/smoke 零扰动，EFI 路无
    // fw_cfg 具名文件 = smoke-image 亦天然缺席。位置约束同 rt 块：sched::
    // init 后 + boot DAIF 屏蔽窗内（enable_irq 前）。表/Event 有意泄漏
    // （有界、boot 生命周期——常驻任务永不退出，泄漏即生命周期，console
    // RX_EV「retain 后永不 release」同族惯例）。块内 spawn 后打
    // `SOAK gate on`（门控自证行，S-1 对抗审查 finding 2）：打印与 spawn
    // 同块 = 「行在 ⟺ soakmon 已 spawn」——缺席侧抽查从「等首拍超时」
    // （潜伏 5 周期 ≈300-600s wall，短窗抽查无判别力）降为短窗 grep 本行。
    if berry_hal_aarch64::fwcfg::find_file(SOAK_PROBE_NAME).is_some() {
        let ht_soak: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        // 表内仅一个哑 Event（rt 块同形）：纯用户位等待 → pi::donor_edge
        // 返 None（零受捐面）+ 私有表（无跨表错捐面）。arg = ObjRef 地址
        // （wait_obj 匹配键——无人 signal 它，唯一醒因 Timeout）。
        let h_soak = ht_soak
            .insert(KernelObj::Event(crate::event::Event::new()), handle::RIGHT_SIGNAL)
            .expect("main: soak 哑 Event 进 soak 表");
        let p_soak = ht_soak
            .get_raw(h_soak, ObjType::Event, 0)
            .expect("main: 取 soak ObjRef")
            .0;
        // prio 8（R-1 同构）：全体常驻（矩阵/console/watchdog/EL0 用户全 0）
        // 之上——心跳到点立即抢占打出，「心跳在 = 调度活」语义干净；瞬态
        // boot bench 对（16/32）之下——boot 窗口零干涉（首拍潜伏 5 周期后
        // 它们早已退出，结构性让位仍是免费保险）。
        berry_sched::spawn_with_tag(task_soakmon, p_soak.as_ptr() as usize, b"soakmon", 8,
                                    ht_soak as *mut HandleTable as usize);
        berry_hal_aarch64::uart_puts(b"SOAK gate on\n");
        // G3-5 候选① C 形（常驻再触发）：soak∧lat 双门都在位 → 装两路
        // 触发 Event（每路一个——恰一等待者/位，杜绝共享事件双等待者的
        // 清位竞速）。复用本表 boot 单例（+2 Event 句柄，有界）；地址置
        // 静态供 waker 侧读。顺序安全：本块微秒级落笔，两路 waker 的静态
        // 读点在各自 boot 周期（秒级）之后——waker prio 0，init 直通本块
        // 不 block = 结构性无竞速。自证行 `LAT trig armed`（门键漂移 =
        // 常驻面静默退化一次性，宿主 COVER + 恰 N+1 行断言双抓）。
        if berry_hal_aarch64::fwcfg::find_file(LAT_PROBE_NAME).is_some() {
            let h_trig_ipc = ht_soak
                .insert(KernelObj::Event(crate::event::Event::new()),
                        handle::RIGHT_SIGNAL)
                .expect("main: lat 触发 Event(ipc) 进 soak 表");
            let p_trig_ipc = ht_soak
                .get_raw(h_trig_ipc, ObjType::Event, 0)
                .expect("main: 取 lat 触发 ObjRef(ipc)")
                .0;
            LAT_TRIG_IPC_OBJ.store(p_trig_ipc.as_ptr() as usize,
                                   core::sync::atomic::Ordering::Release);
            let h_trig_sgi = ht_soak
                .insert(KernelObj::Event(crate::event::Event::new()),
                        handle::RIGHT_SIGNAL)
                .expect("main: lat 触发 Event(sgi) 进 soak 表");
            let p_trig_sgi = ht_soak
                .get_raw(h_trig_sgi, ObjType::Event, 0)
                .expect("main: 取 lat 触发 ObjRef(sgi)")
                .0;
            LAT_TRIG_SGI_OBJ.store(p_trig_sgi.as_ptr() as usize,
                                   core::sync::atomic::Ordering::Release);
            berry_hal_aarch64::uart_puts(b"LAT trig armed\n");
        }
    }

    // 注册回调（HAL→sched 反转，避循环依赖；均须在 enable_irq / 首个用户任务被
    // 调度之前）。IRQ 槽驱动抢占；用户故障槽驱动 G1.5 kill；SGI 槽（义务⑧
    // S-3b b-1）驱动 CPU0 快速重调度（跨核唤醒不等整 tick）。刀1：tick 槽外套
    // 计数包装 [`irq_tick_acct`]（TIMER 到达 + 派发戳入 per-source 表）——转发
    // 原 on_irq_tick，语义零漂移。
    berry_hal_aarch64::set_irq_dispatch(irq_tick_acct);
    berry_hal_aarch64::set_sgi_dispatch(berry_sched::on_sgi_resched);
    berry_hal_aarch64::set_user_fault_exit(berry_sched::user_fault_exit);
    // cbox 黑匣子镜像槽（同上 boot 单线程窗注册；fatal 路在杀链/halt 前回调）。
    berry_hal_aarch64::set_cbox_hook(cbox::on_fault);
    // svcmgr 崩 B 取证仪表槽（自陷点名：EL0 杀链 FAR==0x4000_0000 时读用户
    // 栈 [SP] 打 `selftrap retsite=...`——见 user.rs `selftrap_retsite` 头注）。
    berry_hal_aarch64::set_selftrap_probe(user::selftrap_retsite);
    // EL0 故障站点取证仪表槽（fw_cfg 具名键 `opt/berry/exnsite` 在位才注册——缺席 =
    // 杀链零扰动）：EL0 致命故障的寄存器全集之后打 TTBR0/ASID 对照与 PC/FAR 的页表
    // 走查（见 user.rs `fault_site` 头注）。门控自证行（wdprobe gate on 同款）。
    if berry_hal_aarch64::fwcfg::find_file(EXNSITE_PROBE_NAME).is_some() {
        berry_hal_aarch64::set_fault_site_probe(user::fault_site);
        berry_hal_aarch64::uart_puts(b"exnsite gate on\n");
    }
    // G3-1b 落点①接线：syscall 返回边界检查点（SVC 派发尾空探；sched 侧
    // 自带 irqsave 包络）。零行为变更步——注册与否不改变现役行为（探峰恒空），
    // g3-1c 域解蔽后承重。
    berry_hal_aarch64::set_svc_exit_checkpoint(berry_sched::preempt_checkpoint);
    // 忙核回收驱动点（2026-11-24）：SVC 派发尾回收钩子——退出回收的两条
    // 延迟队列（REAPQ、HT_DRAINQ）原先只在 idle 环与 yield 切回点驱动，常驻
    // 忙核上两处都到不了；通道端点 DEAD 面随 HT_DRAINQ 的滞留一并失守
    //（满队对端的喂入器无帽 BUSY 环卡死 svcmgr 的 boot 链，2026-11-24
    // 实测）。零积压时每次系统调用返回只付 REAPQ_LEN 的一次原子读加
    // HT_DRAINQ_LEN 的一次单字读（`process.rs` `exit_reclaim_svc_tail`
    // 头注）。同上须在 enable_irq 前。
    berry_hal_aarch64::set_svc_tail_reap(crate::process::exit_reclaim_svc_tail);
    // 注册自证：槽里须恰是上面这件。ktest 的直调段在本行之前跑、看不到注册行
    //（任务语境段如 ai_demo 的 bench 在本行之后才被调度、看得到）；喂料自验臂
    // 又是慢红（要等标记超时）——注册行被删或改指时在这里 boot 期 panic，比两处都早。
    // SAFETY: boot 单线程窗（IRQ 未开）；槽由上一行写入。
    assert!(
        unsafe { berry_hal_aarch64::svc_tail_reap_slot() }
            .is_some_and(|f| core::ptr::fn_addr_eq(f, crate::process::exit_reclaim_svc_tail as fn())),
        "SVC 派发尾回收驱动点注册不符"
    );
    // 新任务首切钩子（arch 两个首切蹦床起步第一件事，`FIRST_RUN_HOOK` 槽）：
    // 把本核离场槽里已离场的任务压进 REAPQ——新任务首切不经过任何切换返回点，
    // 没有这一处，本核上一枚离场任务要滞留到下一次恢复点（`sched::departed_flush`
    // 头注）。同上须在 enable_irq 与副核拉起之前。
    // SAFETY: boot 单线程窗（IRQ 未开、副核未起）。
    unsafe { berry_hal_aarch64::set_first_run_hook(berry_sched::departed_flush_hook) };
    // 注册自证：槽里须恰是上面这件（同上）。
    // SAFETY: boot 单线程窗（IRQ 未开）；槽由上一行写入。
    assert!(
        unsafe { berry_hal_aarch64::first_run_hook_slot() }.is_some_and(|f| {
            core::ptr::fn_addr_eq(f, berry_sched::departed_flush_hook as unsafe extern "C" fn())
        }),
        "新任务首切钩子注册不符"
    );
    // G3-1c-1 接线（console 写域解蔽）：with_print_lock 窗包络从 irqsave 换
    // preempt 计数对——enter/+1，exit = 配平 + 按 DAIF 分诊检查点（解蔽窗
    // 出口探峰兑现被双门挡下的切换诉求；屏蔽窗出口跳检查点，零行为差）。
    // 须在 enable_irq 前（首个解蔽窗打印前）注册。
    berry_hal_aarch64::kern_lock::set_preempt_envelope(
        berry_sched::print_window_enter,
        berry_sched::print_window_exit,
    );
    // P5 A-1：RX 通知槽 + 使能 PL011 RX（SPI 33）——均在 DAIF 屏蔽窗内
    // （enable_irq 前）。次序硬约束：通知槽须先注册（槽空时 rx_irq 平凡
    // 跳过——首字节静默落环无人唤醒）；rx_init 的 IMSC.RXIM 最后开（线一拉
    // 高 pending 即真数据，此前 GIC/粘滞已清干净）。
    berry_hal_aarch64::uart::set_rx_notify(rx_irq_notify);
    // SAFETY: MMIO 写；boot 单线程、DAIF 屏蔽。
    unsafe { berry_hal_aarch64::uart::rx_init() };
    // sim-S1（`docs/sim设备通道与契约设计-v1.1.md` §4）：UART1 注入通道全链
    // 接线——**在席门 = fw_cfg 具名键 `opt/berry/simdev`**（GUI P2
    // `opt/berry/display` 同款拓扑真值纪律：justfile 同一行配第二 `-serial`
    // 与此键，键缺 = 设备不存在——0x0904_0000 是洞，盲配即 external abort
    // boot 崩；EFI 路无具名键面 = 门恒闭零扰动；既有 run/smoke 不带键零漂移）。
    // 门开四件（全在 DAIF 屏蔽窗内）：
    // ① simbattery 礼物对进 svcmgr 表（帧 RECV **0x0001_0005** / 回执 SEND
    //   **0x0001_0006**——-kernel rootfs 相专属槽位：EFI-GOP 相 5/6/7 被
    //   fb/info/endB_fb 占（上方块），而 fw_cfg 键在 EFI 不可见 = 两相结构性
    //   互斥；assert = 并存绊网——真并存即拓扑互斥裁决破产，boot 期炸响）；
    // ② task_simcon 私有表（Event 1 / 帧 SEND 2 / 回执 RECV 3——console
    //   私有表同款错捐断根）+ 双通道 pair（endK2/endB2 同款：两端异地入表、
    //   配对延到后插入侧；boot 单线程中间无人能发）+ 静态槽/retain 钉住；
    // ③ 通知槽先注册（rx_notify 同款次序硬约束——槽空时首字节静默落环）；
    // ④ spawn + `uart1_init`（IMSC.RXIM 最后开——线一拉高即真数据，等待者
    //   与任务须已就位）。
    if rootfs_present
        && berry_hal_aarch64::fwcfg::find_file(SIM_DEV_KEY).is_some()
    {
        // ① simbattery 礼物对（svcmgr 表，rootfs 相槽 5/6——simbattery 由
        // svcmgr spawn 时经 SpawnSpec stdin/extra_gifts 领走，M2 后段接线）。
        // 双端 DUPLICATE 位（P3-1）：svcmgr sim 自验 dup(H_SIM_RX/ACK) 探针
        // 铸别名，缺位即 -EACCES 探针降级。
        let h_simb_rx = ht_svcmgr
            .insert(
                KernelObj::Channel(
                    crate::channel::ChannelEnd::try_unpaired(true)
                        .expect("main: 建 sim 帧通道 simbattery 端"),
                ),
                handle::RIGHT_RECV | handle::RIGHT_TRANSFER | handle::RIGHT_DUPLICATE,
            )
            .expect("main: sim 帧 RECV 端进 svcmgr 表");
        assert_eq!(
            h_simb_rx, 0x0001_0005,
            "main: svcmgr 表 sim 帧 RECV 须 0x0001_0005（-kernel 相第 5 插；EFI-GOP 相此槽 = fb VMO——并存即互斥裁决破产）"
        );
        let h_simb_tx = ht_svcmgr
            .insert(
                KernelObj::Channel(
                    crate::channel::ChannelEnd::try_unpaired(true)
                        .expect("main: 建 sim 回执通道 simbattery 端"),
                ),
                handle::RIGHT_SEND | handle::RIGHT_TRANSFER | handle::RIGHT_DUPLICATE,
            )
            .expect("main: sim 回执 SEND 端进 svcmgr 表");
        assert_eq!(
            h_simb_tx, 0x0001_0006,
            "main: svcmgr 表 sim 回执 SEND 须 0x0001_0006（-kernel 相第 6 插）"
        );
        // ② simcon 私有表三插（表序定值断言惯例——错值 boot 期炸响）。
        let ht_sim: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let h_ev = ht_sim
            .insert(
                KernelObj::Event(crate::event::Event::new()),
                handle::RIGHT_SIGNAL,
            )
            .expect("main: UART1 Event 进 simcon 表");
        assert_eq!(h_ev, 0x0001_0001, "main: simcon 表 Event 须首插 0x0001_0001");
        let h_tx = ht_sim
            .insert(
                KernelObj::Channel(
                    crate::channel::ChannelEnd::try_unpaired(true)
                        .expect("main: 建 sim 帧通道 simcon 端"),
                ),
                handle::RIGHT_SEND,
            )
            .expect("main: sim 帧 SEND 端进 simcon 表");
        assert_eq!(h_tx, 0x0001_0002, "main: simcon 表帧 SEND 须 0x0001_0002");
        let h_ack = ht_sim
            .insert(
                KernelObj::Channel(
                    crate::channel::ChannelEnd::try_unpaired(true)
                        .expect("main: 建 sim 回执通道 simcon 端"),
                ),
                handle::RIGHT_RECV,
            )
            .expect("main: sim 回执 RECV 端进 simcon 表");
        assert_eq!(h_ack, 0x0001_0003, "main: simcon 表回执 RECV 须 0x0001_0003");
        // ObjRef 四取：Event（IRQ 通知/清位共用）+ simcon 双端（pair 用）+
        // svcmgr 双端（pair 对侧）。get_raw 即过在表/类型门控。
        let (p_ev, p_tx, p_ack) = (
            ht_sim
                .get_raw(h_ev, handle::ObjType::Event, 0)
                .expect("main: 取 sim Event ObjRef")
                .0,
            ht_sim
                .get_raw(h_tx, handle::ObjType::Channel, 0)
                .expect("main: 取 sim 帧 SEND ObjRef")
                .0,
            ht_sim
                .get_raw(h_ack, handle::ObjType::Channel, 0)
                .expect("main: 取 sim 回执 RECV ObjRef")
                .0,
        );
        let (p_b_rx, p_b_tx) = (
            ht_svcmgr
                .get_raw(h_simb_rx, handle::ObjType::Channel, 0)
                .expect("main: 取 sim 帧 RECV ObjRef")
                .0,
            ht_svcmgr
                .get_raw(h_simb_tx, handle::ObjType::Channel, 0)
                .expect("main: 取 sim 回执 SEND ObjRef")
                .0,
        );
        // SAFETY: 四端刚 insert + get_raw 过（在表、类型 Channel）——pair 完成
        // 互钉（endK2/endB2 同款：两表异地、配对在后插入侧；boot 单线程）。
        unsafe {
            crate::channel::ChannelEnd::pair(p_tx, p_b_rx); // 帧通道
            crate::channel::ChannelEnd::pair(p_b_tx, p_ack); // 回执通道
        }
        // 静态槽 + retain 钉住（RX Event 块同款有意泄漏双保险：永不 close +
        // 永不 release = IRQ 语境无 UAF 面）。
        // SAFETY: boot 单线程写、先于一切任务与 IRQ 读（DAIF 屏蔽窗无竞态）。
        unsafe {
            (*p_ev.as_ptr()).retain();
            *core::ptr::addr_of_mut!(UART1_EV_H) = h_ev;
            *core::ptr::addr_of_mut!(UART1_EV_REF) = Some(p_ev);
            *core::ptr::addr_of_mut!(SIM_TX_H) = h_tx;
            *core::ptr::addr_of_mut!(SIM_ACK_H) = h_ack;
        }
        // ③④ spawn → 通知槽 → 使能（次序硬约束：消费者就位先于线拉高）。
        // prio 0（console 同层常驻——系统转发服务，瞬态验收任务之下靠轮转）。
        berry_sched::spawn_with_tag(
            task_simcon,
            0,
            b"simcon",
            0,
            ht_sim as *mut HandleTable as usize,
        );
        berry_hal_aarch64::uart::set_uart1_notify(uart1_notify);
        // SAFETY: MMIO 写；boot 单线程、DAIF 屏蔽；fw_cfg 门开 = 第二 serial
        // 已配、设备在席（0x0904_0000 非洞）。
        unsafe { berry_hal_aarch64::uart::uart1_init() };
        // sim-S2 A4②：PL061 电源键接线（同门同窗——PL061 板级常在但裸跑/EFI
        // 零扰动，策略门与 UART1 同线）。次序硬约束同 UART1：通知槽先注册、
        // `pl061_init` 内 IMSC 等价面（GPIO_IE）最后开——首脉冲即真到达时
        // 记账/标记面已就位。SPI 39 不在路由表时 init 内 loud 让位（拓扑
        // 漂移在 enable 处炸响，不静默）。
        berry_hal_aarch64::pl061::set_pl061_notify(pl061_notify);
        // SAFETY: MMIO 写；boot 单线程、DAIF 屏蔽；PL061 板级常在（0x0903_0000
        // 恒非洞）——门只裁「是否使能」，不裁「是否存在」。
        unsafe { berry_hal_aarch64::pl061::pl061_init() };
        berry_hal_aarch64::uart_puts(b"SIM gate on\n");
    }
    // S-1 副核 bring-up（`SMP设计草案.md` §3.2/§4）：窗口 = DAIF 屏蔽尾窗
    //（全 spawn/回调注册后、arm_slice/enable_irq 前）——主核 CPU_ON 后静默
    // 轮询心跳，无中断无调度，与副核 bring-up 窗口结构性无重叠（UART 单写者
    // 纪律）。单核（默认 -smp 1）CPU_ON 返回 -2 → 一行降级，boot 继续；
    // EL2 机型 / EFI 路按 conduit 门跳过（见 smp.rs 注）。`SMP ok ncores=2`
    // 仅 -smp 2 双核心跳闭环后打（状态谓词，smoke-smp 专用标记）。
    // 观察轮开关：生产形（`noktest` 在席）不为观察行停那两秒；自检形照旧观察。
    // Wave 0 W0-8a：ktest 完成后在进入多核与 EL0 运行态前启用硬件 PAN（ARMv8.1+
    // 生效，清除 SCTLR.SPAN 并置 PSTATE.PAN=1；ARMv8.0 TCG 自动降级为 no-op）。
    berry_hal_aarch64::uaccess::enable_pan();
    if routes_ok {
        berry_hal_aarch64::smp::smp_bringup(efi_boot, !prod_form());
    }
    if platform.is_some() && !prod_form() { platform_cpu::report(); }
    if routes_ok && !prod_form() { idle_backoff_evidence(); }
    // EAS 异构放置探针：fw_cfg 具名键 `opt/berry/easdt` 在席（probe-arm-dt 合成异构 DT）才跑——
    // 真拓扑上问决策面（重活→最高容量域、轻活→最低容量域），零副作用、零漂移（键缺席不打行）。
    if berry_hal_aarch64::fwcfg::find_file("opt/berry/easdt").is_some() {
        platform_cpu::eas_dt_probe();
    }
    // S-2b PAR 金丝雀门（`docs/SMP-S2实施设计草案-v1.0.md` §5.3）：副核 bring-up
    // 成功（hb2 心跳闭环 → smp_active）才 spawn task_par_probe + 置参与 gate
    //（soak 块同款形态：私有表 + 哑 Event + prio 8 + 有意泄漏）。序硬约束：
    // **spawn 先于 par_enable**——gate 先开而探针缺位 = 副核已开始拉用户任务、
    // 金丝雀缺席；gate 在 arm_slice/enable_irq（主核首 tick）前置位 = 副核
    // 探测环首轮 tick 即可开始参与。`PAR gate on` 自证行与 spawn 同块
    //（SOAK gate on 先例：行在 ⟺ 探针已 spawn）。
    if berry_hal_aarch64::smp::smp_active() {
        let ht_par: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        // 表内仅一个哑 Event（soak 块同形）：纯用户位等待 → pi::donor_edge
        // 返 None（零受捐面）+ 私有表（无跨表错捐面）。无人 signal 它，唯一
        // 醒因 Timeout。
        let h_par = ht_par
            .insert(KernelObj::Event(crate::event::Event::new()), handle::RIGHT_SIGNAL)
            .expect("main: par 哑 Event 进 par 表");
        let p_par = ht_par
            .get_raw(h_par, ObjType::Event, 0)
            .expect("main: 取 par ObjRef")
            .0;
        // prio 8（soakmon 同档）：常驻全体（矩阵/console/watchdog/EL0 用户全 0）
        // 之上——探针醒即抢占读数；boot 瞬态 bench 对（16/32）之下零干涉。
        berry_sched::spawn_with_tag(task_par_probe, p_par.as_ptr() as usize, b"parprobe", 8,
                                    ht_par as *mut HandleTable as usize);
        // S-3b（子案 §9.6 填充点）：bring-up 成功真化拓扑（nr_cpus=2 +
        // capacity[1]）——par_enable 前（gate Release 序先于副核任何读）。
        berry_sched::topo_smp_online();
        // 平台分级随拓扑真化重算（2026-12-10）：`tier::init()` 全仓原本只在 `sched::init()`
        // 调一次——那在 bring-up 之前，`nr_cpus()` 恒 1，分级恒落单核档；上面的
        // `topo_smp_online()` 只刷 `TOPO`、不重算 tier。于是 EAS 放置门、`0x83 policy_bind`
        // 的 AI advisor 写面、utility / background 两档 timer slack 在所有多核机型上读到的
        // 都是单核档（实靴 -smp 2：util_ns=10000000 / bg_ns=20000000 / eas=0 / ai=0；2 核
        // 对称按 `tierface` 分级表应是 `C2MobileHetero`）。这里紧贴拓扑真化再调一次：
        // 重记硬件快照、按现读的压力重出策略（同靴读数 util_ns=15000000 / bg_ns=
        // 200000000 / eas=1 / ai=1）。只有多核开机走到这一行——单核机型停在 `sched::init()`
        // 算的 `C0LowSingle`，逐位不变；ktest 跑在 bring-up 之前、自己调
        // `topo_smp_online()` 也不经过这里，零 ktest 改动。启动参数三键（slice /
        // intent_default / timer_slack）各走各的全局，不经本面。
        berry_sched::tier::init();
        berry_hal_aarch64::smp::par_enable();
        berry_hal_aarch64::uart_puts(b"PAR gate on\n");
    }
    // ---- S-3b b-2（子案 §9.6 义务③④⑤）：LB 金丝雀门控 spawn ----
    // 双门：smp_active（单核 -smp 1 boot 零面——LB 无副核无偷取语义）+
    // fw_cfg `opt/berry/lb` 具名项（smoke-smp 相 3 专递;RT/SOAK 同款「两侧
    // 对读」+ 缺席 = run/smoke 零扰动 + EFI 路天然缺席）。序约束（全体先例
    // 共同）：sched::init 后 + enable_irq 前（boot DAIF 屏蔽窗内 spawn）;
    // **set_lb_match 注册在 spawn 同窗**（sched 采样点 boot 期未启——首 tick
    // 前注入生效,归因零漏）。`LB gate on` 自证行（SOAK/PAR 先例：行在 ⟺
    // lb_master 已 spawn + 判别已注入——smoke 相 3 排障首查行）。
    if berry_hal_aarch64::smp::smp_active()
        && berry_hal_aarch64::fwcfg::find_file(LB_PROBE_NAME).is_some()
    {
        let ht_lb: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        // lb_master 无等待对象（收割走 wait_many 的 WAIT_ANY 哨兵——不挂
        // 哑 Event）,表纯为子 Process/VMO/Thread handle 而立（A45 私有表:
        // 归因键 get_raw 也读它）。arg = 表指针（rt_probe 形态）。
        berry_sched::set_lb_match(Some(lb_match));
        // prio 8（parprobe/soakmon 同档）：收割/打行醒即抢占;burst 造子期
        // 7×4 条 svc 全在自身时间片内连贯（无中途被常驻同级打断的时序面）。
        berry_sched::spawn_with_tag(task_lb_master, ht_lb as *mut HandleTable as usize,
                                    b"lb_master", 8, ht_lb as *mut HandleTable as usize);
        berry_hal_aarch64::uart_puts(b"LB gate on\n");
    }

    // 多核延杀门控探针（延杀刀，2026-12-05；常量 TERM_PROBE_NAME，任务体见 REAPSMP 探针段后）：
    // fw_cfg 具名键 `opt/berry/term` 在位才起驱动任务，缺席 = 各相逐行零扰动。配 `-smp 2` 走
    // 全段（注入口 = tools/smoke-smp.sh 的相 12）；配 `-smp 1` 只走内核任务自标六形就打判决行
    // 退出——单核靴里 K3 的消费点是定的，突变台拿它钉 tick 里当前带标者的自死（驱动头注）。
    // 驱动任务带探针私有表（舰队 handle 与自标形子任务的对象都落在这张表里）。位置：LB 门
    // 之后（同款单门；smp 形的舰队铺核要等副核握手，而探针起跑先等开机验收链走完，所以这里
    // 不再看 smp_active）；sched::init 后 + boot DAIF 屏蔽窗内。
    if berry_hal_aarch64::fwcfg::find_file(TERM_PROBE_NAME).is_some() {
        // 表随探针常驻（lb 门同款 Box::leak）。
        let ht_term: &'static mut crate::handle::HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(crate::handle::HandleTable::new()));
        berry_sched::spawn_with_tag(
            task_term_probe,
            ht_term as *mut crate::handle::HandleTable as usize,
            b"termprobe",
            TERM_PRIO_DRIVER,
            ht_term as *mut crate::handle::HandleTable as usize,
        );
        // storm 门族惯例：行在 ⟺ 门态可 grep 判别；缺席侧零行。
        berry_hal_aarch64::uart_puts(b"TERM gate on\n");
    }
    // ---- S-4 4-3：ASID 回卷 quiesce 门控 spawn（fw_cfg `opt/berry/asidroll`；
    // smoke-smp 相 4 专递——lb 同款双门）----
    // 双门同 LB：smp_active（单核 boot 零面——无他核 stale 面，arm 短路仅
    // 本地失效）+ fw_cfg 具名项（缺席 = run/smoke 零扰动 + EFI 天然缺席）。
    // 同窗约束同全体先例：sched::init 后 + enable_irq 前（boot DAIF 屏蔽窗
    // spawn）。任务 prio 8（parprobe/lb_master 同档），私有空表（A45 归因面
    // 同款——任务零 handle 操作，表纯为 spawn_with_tag 合同）。`ASIDR gate
    // on` 自证行（PAR/LB 先例：行在 ⟺ 任务已 spawn——相 4 排障首查行）。
    if berry_hal_aarch64::smp::smp_active()
        && berry_hal_aarch64::fwcfg::find_file(ASIDROLL_PROBE_NAME).is_some()
    {
        let ht_asidr: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        berry_sched::spawn_with_tag(task_asid_roll, 0, b"asidroll", 8,
                                    ht_asidr as *mut HandleTable as usize);
        berry_hal_aarch64::uart_puts(b"ASIDR gate on\n");
    }
    // ---- S-4 4-4：TLB shootdown canary 压测门控 spawn（fw_cfg
    // `opt/berry/tlbs`；smoke-smp 相 5 专递——lb/asidroll 同款双门）----
    // 双门同前例：smp_active（单核 boot 零面——无 stale TLB 可言）+
    // fw_cfg 具名项（缺席 = run/smoke 零扰动 + EFI 天然缺席）。任务 prio 8
    // （parprobe/lb_master/asidroll 同档）；表 = 私有表（svc 链 handle 落
    // 脚点，caller_table 经 current_tag 取——lb_master 同合同）+ 表内一个哑
    // Event（par 形态：arg = ObjRef 供 block_current 栅障/收割轮询超时醒，
    // 永不置位）；`TLBS gate on` 自证行（相 5 排障首查行）。
    if berry_hal_aarch64::smp::smp_active()
        && berry_hal_aarch64::fwcfg::find_file(TLBS_PROBE_NAME).is_some()
    {
        let ht_tlbs: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let h_tlbs_ev = ht_tlbs
            .insert(KernelObj::Event(crate::event::Event::new()), handle::RIGHT_SIGNAL)
            .expect("main: tlbs 哑 Event 进 tlbs 表");
        let p_tlbs_ev = ht_tlbs
            .get_raw(h_tlbs_ev, ObjType::Event, 0)
            .expect("main: 取 tlbs ObjRef")
            .0;
        berry_sched::spawn_with_tag(task_tlbs, p_tlbs_ev.as_ptr() as usize, b"tlbs", 8,
                                    ht_tlbs as *mut HandleTable as usize);
        berry_hal_aarch64::uart_puts(b"TLBS gate on\n");
    }
    // ---- S-5b 相 6：ALLOC churn 压测门控 spawn（fw_cfg `opt/berry/alloc`；
    // smoke-smp 相 6 专递——前例同款双门）----
    // 双门同前例：smp_active（单核 boot 零面——无对核铺位）+ fw_cfg 具名项
    // （缺席 = run/smoke 零扰动 + EFI 天然缺席）。任务 prio 8（tlbs 同档）；
    // 表 = 私有表 + 一个哑 Event（arg = ObjRef 供 storm_poll 超时醒，永不
    // 置位）；`ALLOC gate on` 自证行（相 6 排障首查行）。
    if berry_hal_aarch64::smp::smp_active()
        && berry_hal_aarch64::fwcfg::find_file(ALLOC_PROBE_NAME).is_some()
    {
        let ht_alloc: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let h_alloc_ev = ht_alloc
            .insert(KernelObj::Event(crate::event::Event::new()), handle::RIGHT_SIGNAL)
            .expect("main: alloc 哑 Event 进 alloc 表");
        let p_alloc_ev = ht_alloc
            .get_raw(h_alloc_ev, ObjType::Event, 0)
            .expect("main: 取 alloc ObjRef")
            .0;
        berry_sched::spawn_with_tag(task_alloc, p_alloc_ev.as_ptr() as usize, b"alloc", 8,
                                    ht_alloc as *mut HandleTable as usize);
        berry_hal_aarch64::uart_puts(b"ALLOC gate on\n");
    }
    // ---- S-5b 相 7：HT 风暴压测门控 spawn（fw_cfg `opt/berry/ht`；smoke-smp
    // 相 7 专递——alloc 同款双门）----
    // 结构同相 6（表 + 哑 Event + prio 8 + `HT gate on` 自证行）。
    if berry_hal_aarch64::smp::smp_active()
        && berry_hal_aarch64::fwcfg::find_file(HT_PROBE_NAME).is_some()
    {
        let ht_storm: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let h_ht_ev = ht_storm
            .insert(KernelObj::Event(crate::event::Event::new()), handle::RIGHT_SIGNAL)
            .expect("main: ht 哑 Event 进 ht 表");
        let p_ht_ev = ht_storm
            .get_raw(h_ht_ev, ObjType::Event, 0)
            .expect("main: 取 ht ObjRef")
            .0;
        berry_sched::spawn_with_tag(task_ht, p_ht_ev.as_ptr() as usize, b"htstorm", 8,
                                    ht_storm as *mut HandleTable as usize);
        berry_hal_aarch64::uart_puts(b"HT gate on\n");
    }
    // ---- S-5c 相 8：PP ping-pong 压测门控 spawn（fw_cfg `opt/berry/pp`；
    // smoke-smp 相 8 专递——alloc/ht 同款双门）----
    // 结构同相 6/7（表 + 哑 Event + prio 8 + `PP gate on` 自证行）。
    if berry_hal_aarch64::smp::smp_active()
        && berry_hal_aarch64::fwcfg::find_file(PP_PROBE_NAME).is_some()
    {
        let ht_pp: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        let h_pp_ev = ht_pp
            .insert(KernelObj::Event(crate::event::Event::new()), handle::RIGHT_SIGNAL)
            .expect("main: pp 哑 Event 进 pp 表");
        let p_pp_ev = ht_pp
            .get_raw(h_pp_ev, ObjType::Event, 0)
            .expect("main: 取 pp ObjRef")
            .0;
        berry_sched::spawn_with_tag(task_pp, p_pp_ev.as_ptr() as usize, b"pp", 8,
                                    ht_pp as *mut HandleTable as usize);
        berry_hal_aarch64::uart_puts(b"PP gate on\n");
    }
    // ---- 相 9：TLDUEL 对飞自解确定性验证门控 spawn（fw_cfg
    // `opt/berry/tlbduel`；smoke-smp 相 9 专递——pp 同款双门）----
    // 双门同前例：smp_active（单核 boot 无对核、无对飞可言）+ fw_cfg 具名项
    //（缺席 = run/smoke 零扰动 + EFI 天然缺席）。只 spawn root 半边（prio 8
    // 前例同档；私有表纯为 spawn_with_tag 合同——本任务零 handle 操作）；
    // 副核半边无任务可 spawn（调度器结构性不让内核任务上副核——见
    // `tlduel_sec_half` 注），由 root 经一次性令牌请副核 park 环入场。
    // `TLDUEL gate on` 自证行（前例同款：行在 ⟺ 任务已 spawn——相 9 排障
    // 首查行）。
    if berry_hal_aarch64::smp::smp_active()
        && berry_hal_aarch64::fwcfg::find_file(TLDUEL_PROBE_NAME).is_some()
    {
        let ht_tlduel: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        berry_sched::spawn_with_tag(task_tlduel, 0, b"tlduel", 8,
                                    ht_tlduel as *mut HandleTable as usize);
        berry_hal_aarch64::uart_puts(b"TLDUEL gate on\n");
    }
    // ---- 相 10：PTCHURN 门控（fw_cfg `opt/berry/ptchurn`；smoke-smp 相 10
    // 专递——前例同款双门）----
    // 臂体归 `ktest::ptchurn_smp_arm`（页表帧 churn 的 SMP 面，产物行
    // `PTCHURN ok … leak=0` 由其打印）。自证行打在臂函数之前（行在 ⟺ 门
    // 已过且 smp_active——臂内断言炸时排障以 panic 行为准）。
    if berry_hal_aarch64::smp::smp_active()
        && berry_hal_aarch64::fwcfg::find_file(PTCHURN_PROBE_NAME).is_some()
    {
        berry_hal_aarch64::uart_puts(b"PTCHURN gate on\n");
        crate::ktest::ptchurn_smp_arm();
    }
    // ---- S-5d：soakload 满载载荷门控 spawn（fw_cfg `opt/berry/soakload`；
    // tools/soak-smp.sh 专递——alloc/ht/pp 同款双门）----
    // D2 裁决（SMP-S5 草案 §2）：双核 soak 满载载荷 = 内核门控 EL0 fleet
    //（root 家核 churn + 写者钉到对核互抢轮转）。master prio 0（全体
    // 常驻同档——boot 期一次性 spawn 链后即永睡，不与 soakmon prio-8 心跳
    // 争档）；自证行 `SOAKLOAD fleet on n=` 由 master 在舰队真 spawn 后打
    //（with_print_lock，enable_irq 后语境）——行在 ⟺ 载荷已在打，比 gate
    // 块先打更贴断言语义（ALLOC gate on 先例打在 master spawn 前，但相 6
    // 载荷是一次性有限轮，此处载荷即被测对象本体）。
    if berry_hal_aarch64::smp::smp_active()
        && berry_hal_aarch64::fwcfg::find_file(SOAKLOAD_PROBE_NAME).is_some()
    {
        let ht_sl: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        // 表内仅一个哑 Event（soak 块同形）：master 永睡的死线轮转等待对象
        //（无人 signal，唯一醒因 Timeout）。
        let h_sl_ev = ht_sl
            .insert(KernelObj::Event(crate::event::Event::new()), handle::RIGHT_SIGNAL)
            .expect("main: soakload 哑 Event 进表");
        let p_sl_ev = ht_sl
            .get_raw(h_sl_ev, ObjType::Event, 0)
            .expect("main: 取 soakload ObjRef")
            .0;
        berry_sched::spawn_with_tag(task_soakload, p_sl_ev.as_ptr() as usize, b"soakload", 0,
                                    ht_sl as *mut HandleTable as usize);
    }
    // ---- G3-4b：bench-lat SGI 路门控 spawn（fw_cfg `opt/berry/lat`——与
    // IPC 路同键双消费者，bench.py --lat 单 boot 收两路；pp 同款双门）----
    // 双门：smp_active（SGI 路 = EL0 sleeper spread→CPU1 的跨核对，单核无
    // 形态）+ fw_cfg 具名项（与 IPC 路共用 `opt/berry/lat`——缺席 =
    // run/smoke 零扰动 + EFI 天然缺席）。waker prio 0（soakload master
    // 同档：纯背景司机，被测方 sleeper 在 CPU1 不受 CPU0 档位干扰）。
    // ARMED 置位在 spawn 前同块（钩子三落点此起恒可入；Release 写 +
    // thread_start 锁链保 CPU1 可见序）。`LATSGI gate on` 自证行（storm
    // 门族同款：行在 ⟺ waker 已 spawn——缺席侧抽查短窗 grep 判别）。
    if berry_hal_aarch64::smp::smp_active()
        && berry_hal_aarch64::fwcfg::find_file(LAT_PROBE_NAME).is_some()
    {
        let ht_latsgi: &'static mut HandleTable =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
        // 表内仅一个哑 Event（storm master 族同形：表 = fleet spawn 的 svc
        // 落脚点，Event 纯占位无等待面）。
        let h_latsgi_ev = ht_latsgi
            .insert(KernelObj::Event(crate::event::Event::new()), handle::RIGHT_SIGNAL)
            .expect("main: latsgi 哑 Event 进表");
        let p_latsgi_ev = ht_latsgi
            .get_raw(h_latsgi_ev, ObjType::Event, 0)
            .expect("main: 取 latsgi ObjRef")
            .0;
        LATSGI_ARMED.store(true, core::sync::atomic::Ordering::Release);
        berry_sched::spawn_with_tag(task_latsgi_wak, p_latsgi_ev.as_ptr() as usize,
                                    b"latsgi", 0, ht_latsgi as *mut HandleTable as usize);
        berry_hal_aarch64::uart_puts(b"LATSGI gate on\n");
    }
    // ---- 审计刀 K1/K2：entrychk 门控 spawn（fw_cfg `opt/berry/entrychk`；
    // 单核机型即可，不依赖 smp_active）----
    // 键在位才 spawn task_entrychk（K1 崩溃退出码 / K2 入口寄存器的 EL0 真路径
    // 验收——ktest 在 sched::init 前跑，两面都盖不到）；缺席 = run/smoke 零
    // 输出零扰动，EFI 路天然缺席。同窗约束同全体先例：sched::init 后 +
    // enable_irq 前（boot DAIF 屏蔽窗 spawn）。任务 prio 8（lb_master 同档）；
    // 表 = 私有表（svc 链 handle 落脚点——caller_table 经 current_tag 取，
    // lb_master 同合同）。**须与 demo-face=off 同靴**（样本一多杀一个 EL0
    // 任务，demo-face 在时 G1.5 watchdog 杀数断言必 panic——详
    // ENTRYCHK_PROBE_NAME 头注）。`entrychk gate on` 自证行（PAR/LB 先例：
    // 行在 ⟺ 任务已 spawn）；判读再加任务自打的 `ENTRYCHK ok n=3`。
    if berry_hal_aarch64::fwcfg::find_file(ENTRYCHK_PROBE_NAME).is_some() {
        if demo_face_on() {
            // 约束执法（ENTRYCHK_PROBE_NAME 头注）：探针多杀一个 EL0 任务，
            // 演示舰队在时 G1.5 watchdog 的杀数断言必停机——不起探针，打
            // 诊断行（`ENTRYCHK ok` 缺席 = 跑架红）。
            berry_hal_aarch64::uart_puts(
                b"entrychk gate: needs opt/berry/demo-face=off -- probe not started\n",
            );
        } else {
            let ht_ec: &'static mut HandleTable =
                alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
            berry_sched::spawn_with_tag(task_entrychk, 0, b"entrychk", 8,
                                        ht_ec as *mut HandleTable as usize);
            berry_hal_aarch64::uart_puts(b"entrychk gate on\n");
        }
    }
    // 武装首个时间片 + 解蔽 IRQ：之后 timer 每 slice（10Hz）落 exception_irq → on_irq_tick。
    // SAFETY: 写 CNTV_CTL/CVAL（绝对截止）；EL1。arm_slice 设 ENABLE+不屏蔽（0b01）。
    // 刀 15 同面（x86 已有 `X86 BSP-TICKLESS`）：稳态 BSP tick 遥测——静默 3 s 后数 1 s 内 cpu0
    // 的定时器触发次数。空闲 BSP 只剩采样任务自己的到点 → 应 ≈1；周期拍模型下 ≈100。
    if !berry_sched::spawn_kernel_on_cpu(bsp_tickless_task, 0, b"a64-bsp-tickless", 0) {
        berry_hal_aarch64::uart_puts(b"A64 FAIL: bsp tickless telemetry enqueue\n");
    }
    unsafe { berry_hal_aarch64::timer::arm_slice() };
    berry_hal_aarch64::enable_irq();
    berry_sched::yield_now(); // idle(main) 让出 → task_a；timer 每 slice 抢占切到 task_b → A/B 交替。
    // 不可达（忙循环任务不退出）；防御兜底：若被切回则进 tickless idle。
    // 06 号修窗件 1：demo-face 门关时 task_a/b 不在——idle_loop 即常态归途
    //（runqueue 清空 → tickless park → wfi，QEMU vCPU 真睡）。
    berry_sched::idle_loop();
}

/// 忙循环任务 A（Step 5/6 demo）：纯忙转、不打 yield——证 timer 驱动。
/// Step 5：`on_irq` 不 switch → task_a 独占、task_b 饿死（无 `B` 输出）。
/// Step 6：`on_irq` 接 switch → task_a/task_b 在 slice 下交替。
/// 2b-2：arg = 本任务私有页 magic；每次打印节流点经当前 TTBR0 读私有页自证
/// （隔离金丝雀——切错表/泄漏立即 panic 暴露）。
extern "C" fn task_a(arg: usize) -> ! {
    let magic = arg as u64;
    static A_COUNT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    loop {
        let c = A_COUNT.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        if c >= A_PRINT_EVERY {
            A_COUNT.store(0, core::sync::atomic::Ordering::Relaxed);
            // SAFETY: 读自身 AS 的私有页（Normal 映射）；错值非安全问题是正确性问题。
            let v = unsafe { core::ptr::read_volatile(aspace::USER_VA as *const u64) };
            assert_eq!(v, magic, "task_a AS 隔离破坏：私有页读到对端内容");
            // G43 拼行（S-2b 副核参与前防 switches= 金丝雀行撕入矩阵字符流）。
            berry_hal_aarch64::kern_lock::with_print_lock(|| {
                berry_hal_aarch64::uart_puts(b"A");
            });
        }
    }
}

/// 忙循环任务 B（同 A，打 `B`）。Step 5 饿死（无切换）；Step 6 被调起。
extern "C" fn task_b(arg: usize) -> ! {
    let magic = arg as u64;
    static B_COUNT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    loop {
        let c = B_COUNT.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        if c >= B_PRINT_EVERY {
            B_COUNT.store(0, core::sync::atomic::Ordering::Relaxed);
            // SAFETY: 同 task_a。
            let v = unsafe { core::ptr::read_volatile(aspace::USER_VA as *const u64) };
            assert_eq!(v, magic, "task_b AS 隔离破坏：私有页读到对端内容");
            // G43 拼行（同 task_a）。
            berry_hal_aarch64::kern_lock::with_print_lock(|| {
                berry_hal_aarch64::uart_puts(b"B");
            });
        }
    }
}

/// A/B 的打印节流阈值（迭代次数）。小→刷屏（直观见交替）；大→低噪（soak 时虚拟时间
/// 不被 UART 背压吃掉，switches 计数贴近 wall-clock × SLICE_HZ）。SOAK=1 为低噪 soak。
const A_PRINT_EVERY: u32 = 2_000_000;
const B_PRINT_EVERY: u32 = 2_000_000;
// good 的节流阈值 3-2 起 baked 进用户模板（movz x9, #0x30, lsl #16 ≈ 3.1M）——
// 入口 x0 改传 root Vmar handle（首能力）。

/// task_a/task_b 私有页 magic（2b-2 隔离金丝雀；互异且非零）。
const TASK_A_MAGIC: u64 = 0x00A5_C0DE_AAAA_0001;
const TASK_B_MAGIC: u64 = 0x00B6_C0DE_BBBB_0002;

/// 4-0 睡眠/唤醒验收的等待对象标识（静态地址 = `wake_matching` 的 obj 匹配键，
/// 不透明 token——4-1 起该语义交给 Event/Channel 的 ObjRef 地址）。
static SLEEP_OBJ: u8 = 0;

/// sleeper 双路径全过标志（唤醒环 watchdog 断言的门槛——置位即两条 boot
/// 唤醒记录已落 `telemetry::WAKE_RING`，断言才不赌 boot 时序）。单核 v1
/// Relaxed 足够（读写都在屏蔽窗/单核串行语境；S-2 起口径不变——内核任务
/// 全钉 CPU0，副核 pick 过滤只放行 EL0 钉核任务，读写同核串行保持）。
pub static BLOCK_BOOT_DONE: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// 4-0 sleeper：两条唤醒路径各验一遍，全绿打 `BLOCK ok`。
///
/// - 路径 1（超时自醒 'T'）：纯 sleep 1 slice——醒因必 Timeout 且实际醒来
///   ≥ deadline（tick 粗粒度扫描：到期后最迟一个 slice 被摘）。
/// - 路径 2（条件唤醒 'K'）：挂 SLEEP_OBJ 无限等（deadline=MAX），由 waker 的
///   `wake_matching` 摘醒——醒因必 Signaled（单核屏蔽窗原子：唤醒方只在匹配
///   时摘队，不存在虚假唤醒；醒后重验条件的兜底语义归 4-1 调用方）。
///
/// block_current 契约：内核任务显式 disable → block → 续行后 enable（对称
/// 包络，同 yield_now 模式；SVC 语境无此步——eret 自然解蔽）。S-2 E0 起
/// 直调位点统一升级 klock_enter/klock_exit（F31，草案 §2.3——包络含取
/// KERN_LOCK + Task 位，block_current 内舞蹈按位放锁/重取）。
/// 稳态 BSP tick 遥测任务（见 rust_main 尾）：三段 1 s 超时阻塞静默，再数 1 s 内 cpu0 的定时器触发。
/// 注意：aarch64 ktest 镜像的稳态**不空闲**（忙循环任务 / ktest 舰队仍在跑），数字含抢占拍——
/// 2026-11 实测 33/s；它不是"BSP tickless"的证据，只是与 x86 同面的读数。
extern "C" fn bsp_tickless_task(_arg: usize) -> ! {
    use berry_hal_aarch64::kern_lock::{klock_enter, klock_exit};
    use berry_hal_aarch64::{timer, uart_put_dec, uart_puts};
    // 两轮采样：boot 后 ~4 s（ktest 刚结束、kt_prefault 仍在等子进程——kt_pf_pager 2ms 轮询，~80 拍/s
    // 是正当的 ktest 尾巴）与 ~90 s 后（真稳态：实测 6 拍/s，全部是 user_svcmgr_pager 的 50ms 轮询）。
    for round in 0..2 {
        let hz = timer::cntfrq().max(1);
        let pre = if round == 0 { 3 } else { 86 };
        for _ in 0..pre {
            klock_enter();
            let _ = berry_sched::block_current(0, 0, timer::cntvct().wrapping_add(hz));
            klock_exit();
        }
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            uart_puts(b"A64 BSP-TICKLESS round=");
            uart_put_dec(round);
        });
        sample_once();
    }
    berry_sched::exit_current()

}

/// 一轮 BSP 定时器唤醒采样（1 s 窗）+ 唤醒源/被唤醒任务直方图/prefault pager 诊断。
fn sample_once() {
    use berry_hal_aarch64::kern_lock::{klock_enter, klock_exit};
    use berry_hal_aarch64::{timer, uart_put_dec, uart_puts};
    let hz = timer::cntfrq().max(1);
    let slots = crate::telemetry::WAKE_SRC_TABLE.len().min(64);
    let mut before = [[0u64; 2]; 64];
    for i in 0..slots {
        let r = &crate::telemetry::WAKE_SRC_TABLE[i];
        before[i] = [r.wakes.load(core::sync::atomic::Ordering::Relaxed), r.irq_count.load(core::sync::atomic::Ordering::Relaxed)];
    }
    let pf0 = (
        crate::ktest::PF_SUPPLIED.load(core::sync::atomic::Ordering::Relaxed),
        crate::ktest::PF_RETRIED.load(core::sync::atomic::Ordering::Relaxed),
    );
    crate::telemetry::woken_hist_reset();
    let t0 = timer::cpu_fires(0);
    klock_enter();
    let _ = berry_sched::block_current(0, 0, timer::cntvct().wrapping_add(hz));
    klock_exit();
    let n = timer::cpu_fires(0).saturating_sub(t0);
    crate::telemetry::woken_hist_stop();
    // 打印锁：ktest 舰队的输出仍可能在别的核上并发写 UART（首跑打花成 "BABA…BABA64"）。
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        uart_puts(b" ticks_per_s=");
        uart_put_dec(n);
        // ktest prefault pager 的存活与活动（安静镜像里 BSP 75 拍/s 的主源）：DONE 标志 + 窗内供给/重试增量。
        uart_puts(b" pf:done=");
        uart_put_dec(u64::from(crate::ktest::PF_DONE.load(core::sync::atomic::Ordering::Relaxed)));
        uart_puts(b",supplied=");
        uart_put_dec(u64::from(crate::ktest::PF_SUPPLIED.load(core::sync::atomic::Ordering::Relaxed)));
        uart_puts(b",retried=");
        uart_put_dec(u64::from(crate::ktest::PF_RETRIED.load(core::sync::atomic::Ordering::Relaxed)));
        uart_puts(b",supplied+");
        uart_put_dec(crate::ktest::PF_SUPPLIED.load(core::sync::atomic::Ordering::Relaxed).saturating_sub(pf0.0) as u64);
        uart_puts(b",retried+");
        uart_put_dec((crate::ktest::PF_RETRIED.load(core::sync::atomic::Ordering::Relaxed) - pf0.1) as u64);
        uart_puts(b",pager spawned/exited=");
        uart_put_dec(u64::from(crate::ktest::PF_PAGER_SPAWNED.load(core::sync::atomic::Ordering::Relaxed)));
        uart_puts(b"/");
        uart_put_dec(u64::from(crate::ktest::PF_PAGER_EXITED.load(core::sync::atomic::Ordering::Relaxed)));
        // 窗内被唤醒任务直方图（任务名字 FNV-1a id；离线反查名字）。
        for i in 0..16 {
            if let Some((id, cnt)) = crate::telemetry::woken_hist(i) {
                uart_puts(b" wh:0x");
                berry_hal_aarch64::uart_put_hex64(u64::from(id));
                uart_puts(b"=");
                uart_put_dec(u64::from(cnt));
            }
        }
        if crate::telemetry::woken_hist_other() != 0 {
            uart_puts(b" wh:other=");
            uart_put_dec(u64::from(crate::telemetry::woken_hist_other()));
        }
        for i in 0..slots {
            let r = &crate::telemetry::WAKE_SRC_TABLE[i];
            let dw = r.wakes.load(core::sync::atomic::Ordering::Relaxed).saturating_sub(before[i][0]);
            let di = r.irq_count.load(core::sync::atomic::Ordering::Relaxed).saturating_sub(before[i][1]);
            if dw != 0 || di != 0 {
                uart_puts(b" wsrc[");
                uart_put_dec(i as u64);
                uart_puts(b"]=");
                uart_put_dec(dw);
                uart_puts(b"(f=");
                uart_put_dec(r.flags.load(core::sync::atomic::Ordering::Relaxed) as u64);
                uart_puts(b",irq=");
                uart_put_dec(di);
                uart_puts(b",last=0x");
                berry_hal_aarch64::uart_put_hex64(u64::from(r.last_woken_id.load(core::sync::atomic::Ordering::Relaxed)));
                uart_puts(b")");
            }
        }
        uart_puts(b"\n");
    });
}

extern "C" fn task_sleeper(_arg: usize) -> ! {
    use berry_sched::WakeReason;
    let slice = berry_hal_aarch64::timer::slice_cycles();
    // 路径 1：超时自醒。
    berry_hal_aarch64::kern_lock::klock_enter();
    let t0 = berry_hal_aarch64::timer::cntvct();
    let r = berry_sched::block_current(0, 0, t0 + slice);
    berry_hal_aarch64::kern_lock::klock_exit();
    let elapsed = berry_hal_aarch64::timer::cntvct() - t0;
    assert!(r == WakeReason::Timeout, "sleeper: 超时路径醒因非 Timeout");
    assert!(elapsed >= slice, "sleeper: 超时醒来早于 deadline");
    berry_hal_aarch64::uart_puts(b"T");
    // 路径 2：条件唤醒（无限等——无哨兵，deadline=MAX 等价）。**只等用户位**
    // 1<<33（内核永不置位）——4-3b 起 `donor_edge` 的不变量是「请求位含内核
    // 派生位（READABLE/WRITABLE）⟹ wait_obj 是真 channel ObjRef」：SLEEP_OBJ
    // 是不透明 token（u8 静态，非对象），带派生位睡它 = 让 PI 图解引用垃圾
    // 指针（曾以 !0 触发 pi.rs 对齐 panic 实证）。
    berry_hal_aarch64::kern_lock::klock_enter();
    let r2 = berry_sched::block_current(&SLEEP_OBJ as *const u8 as usize, 1 << 33, u64::MAX);
    berry_hal_aarch64::kern_lock::klock_exit();
    assert!(r2 == WakeReason::Signaled, "sleeper: 条件路径醒因非 Signaled");
    // 双路径全过——置门槛放行 watchdog 唤醒环断言（此刻两条 boot 唤醒记录必
    // 已落环：钩子在唤醒时刻发射，先于 sleeper 续行到这里）。
    BLOCK_BOOT_DONE.store(true, core::sync::atomic::Ordering::Relaxed);
    // S-4 4-2：双核窗标记行 PRINT_LOCK 收编（bringup 后裸打与副核调度打印
    // 并发即字节撕行 = smoke 假阴性 240s 超时——实测本行与 sS2b steal 撞拍）。
    // 这一行只在自检形有意义：开机双模式 §9，生产形连这一对任务都不起（见 spawn 处）。
    if !prod_form() {
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"K BLOCK ok\n");
        });
    }
    berry_sched::exit_current()
}

/// 4-0 waker：轮询 `wake_matching(SLEEP_OBJ, 1<<33)` 直到 sleeper 双路径全过。
/// 未挂上时零副作用——单核屏蔽窗原子保证无丢唤醒：要么本循环先扫（sleeper
/// 稍后挂上，下轮摘到）、要么 sleeper 已挂（本轮即摘）。轮询体 IRQ 基本解蔽
/// → tick 正常抢占 → sleeper 得以上 CPU 挂队。（置位集与 sleeper 的请求位
/// 同步收窄到用户位 1<<33——理由见路径 2 注释。）
///
/// **收工判据 = sleeper 侧 `BLOCK_BOOT_DONE`**（4-5a 修正）：4-2b 起
/// `wake_matching` 对 `WAIT_ANY` 哨兵睡眠者（wait_many）「任何对象、任何
/// 非零位」都命中——ponger 稳态全程挂哨兵，本循环的定向轮询会误摘它一票，
/// 返回计数混入哨兵误醒（可能 1 也可能 ≥2），不再可信。改看 sleeper 置的
/// 完成标志：定向唤醒语义不变（SLEEP_OBJ+1<<33 的精确匹配只可能来自本循
/// 环；被误醒的哨兵者由其重验循环自行回睡（4-2b 设计内行为，无害）。
///
/// 只在自检形被拉起：忙转占在最高优先级上，生产形不起这一对（spawn 处注）。
extern "C" fn task_waker(_arg: usize) -> ! {
    while !BLOCK_BOOT_DONE.load(core::sync::atomic::Ordering::Relaxed) {
        berry_hal_aarch64::kern_lock::klock_enter();
        berry_sched::wake_matching(&SLEEP_OBJ as *const u8 as usize, 1 << 33);
        berry_hal_aarch64::kern_lock::klock_exit();
        // 降频小忙转（可被 tick 抢占）。
        for _ in 0..100_000 {
            core::hint::spin_loop();
        }
    }
    berry_sched::exit_current()
}

/// 4-1 waker2 的 EL1 真 SVC 往返（ktest `svc6` 同款裁 4 参）：x0=nr（进）/
/// ret（出）、x1..x3=参。走 current-EL SVC 向量 → HAL dispatch → 语义层——
/// 全真 syscall 链（非直调 handler）。
fn svc4(nr: u64, a1: u64, a2: u64, a3: u64) -> i64 {
    let ret: u64;
    // SAFETY: 同步异常；dispatch 只回写 x0。
    unsafe {
        core::arch::asm!(
            "svc #0",
            inout("x0") nr => ret,
            in("x1") a1,
            in("x2") a2,
            in("x3") a3,
            options(nostack, preserves_flags),
        );
    }
    ret as i64
}

/// 4-1 waker2：boot 期睡 3 slice 后经**真 SVC** 对内核侧表 handle 发
/// `object_signal(h, 0, U4)`——唤醒链全真：EL1 SVC 入口 → 语义层 signal →
/// `wake_matching` → waiter 醒来重验命中。再睡 1 slice 让 waiter 跑完三路进
/// 稳态，打关卡标记 `WAIT ok`（smoke 第 15）。waiter 断链被杀 → 杀数超 1 →
/// watchdog 错杀断言拦下（无需本任务二次确认）。
/// P5-0 位拆分（P4 收官审计修复）：signal 用握手专用位 U4=1<<38 且 waiter
/// 三处清位豁免之——本信号相对 waiter 三路是**任意相位**（3 slice 只是 boot
/// 常态时延，非契约；PI 错捐等放大器可让相位漂移，早到/迟到两相位都须过，
/// 见 user.rs waiter 头注）。
extern "C" fn task_waker2(arg: usize) -> ! {
    use crate::syscall::{NR_CLOCK_READ, NR_OBJECT_SIGNAL, NR_THREAD_SLEEP};
    let h_kernel = arg as u32;
    // SAFETY: 只读 CNTFRQ / slice 常量（timer::init 后恒有效）。
    let freq = berry_hal_aarch64::timer::cntfrq();
    assert!(freq != 0, "waker2: CNTFRQ 异常");
    let slice_ns = berry_hal_aarch64::timer::slice_cycles() * 1_000_000_000 / freq;
    let mut now: u64 = 0;
    // SAFETY: svc 同步异常；now 为本任务私有栈变量（内核高半，copy_out 直拷）。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "waker2: clock_read");
    assert_eq!(
        svc4(NR_THREAD_SLEEP as u64, now + 3 * slice_ns, 0, 0),
        0,
        "waker2: thread_sleep 3 slice"
    );
    // 置位握手专用位 U4=1<<38（4-2 位空间起 Event 用户位在高 32 半；waiter
    // 清位豁免 U4——本信号任意相位无竞速，见 user.rs waiter 头注）。
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, h_kernel as u64, 0, 1 << 38),
        0,
        "waker2: object_signal U4"
    );
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "waker2: clock_read 2");
    assert_eq!(
        svc4(NR_THREAD_SLEEP as u64, now + slice_ns, 0, 0),
        0,
        "waker2: thread_sleep 1 slice（让 waiter 收尾）"
    );
    // S-4 4-2：双核窗标记行 PRINT_LOCK 收编（同 K BLOCK——裸打撕行面）。
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"W WAIT ok\n");
    });
    berry_sched::exit_current()
}

/// 4-3b 三任务的 EL1 真 SVC 往返（waker2 `svc4` 同款扩到 6 参）：channel_send/
/// recv（5 参）与 object_wait_one（4 参）的载体，x0=nr（进）/ret（出）。
fn svc6(nr: u64, a1: u64, a2: u64, a3: u64, a4: u64, a5: u64, a6: u64) -> i64 {
    let ret: u64;
    // SAFETY: 同步异常；dispatch 只回写 x0（ktest `svc6` 同款）。
    unsafe {
        core::arch::asm!(
            "svc #0",
            inout("x0") nr => ret,
            in("x1") a1,
            in("x2") a2,
            in("x3") a3,
            in("x4") a4,
            in("x5") a5,
            in("x6") a6,
            options(nostack, preserves_flags),
        );
    }
    ret as i64
}

/// 4-3b pi_server（prio 0，受捐方）：先挂 Event E（用户位 1<<35，100s 帽）睡
/// ——client 的 8 条 PING 此刻已在 endS 队列堆着（server 没人 recv），本任务
/// 的「处理慢」由睡 E 模拟（下游依赖）。被 probe 的 signal 唤醒后醒来 recv
/// ×8 腾位（第一条即唤醒 client 的 WRITABLE）→ exit。醒来时 `pi_inherited`
/// 冻结随行（「server 处理消息期间持有」的 v1 形态——冻结面由 ktest J 段
/// 机器断言，本任务只走功能闭环）。
extern "C" fn task_pi_server(arg: usize) -> ! {
    use crate::syscall::{NR_CHANNEL_RECV, NR_CLOCK_READ, NR_OBJECT_WAIT_ONE};
    let h_end_s = arg as u32;
    let h_ev = (arg >> 32) as u32;
    let mut now: u64 = 0;
    // SAFETY: svc 同步异常；now 为本任务私有栈变量（内核高半，copy_out 直拷）。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "pi_server: clock_read");
    let mut observed = 0u64;
    let pobs = core::ptr::addr_of_mut!(observed) as u64;
    assert_eq!(
        svc6(NR_OBJECT_WAIT_ONE as u64, h_ev as u64, 1 << 35,
             now + 100 * 1_000_000_000, pobs, 0, 0),
        0,
        "pi_server: wait E（被 probe signal 唤醒）"
    );
    // 醒来（冻结 boost 随行）：清空 endS 队列——第一条 recv 即 wake client。
    let mut buf = [0u8; 8];
    let mut hs = [0u32; 4];
    let (mut n, mut nh): (u64, u64);
    for i in 0..8 {
        // 容量 in-out：每次 recv 前重置（实际值出参回写）。
        n = 8;
        nh = 4;
        assert_eq!(
            svc6(NR_CHANNEL_RECV as u64, h_end_s as u64, buf.as_mut_ptr() as u64,
                 core::ptr::addr_of_mut!(n) as u64, hs.as_mut_ptr() as u64,
                 core::ptr::addr_of_mut!(nh) as u64, 0),
            0,
            "pi_server: recv 第 {} 条（腾位）", i + 1
        );
    }
    berry_sched::exit_current()
}

/// 4-3b pi_probe（prio 0，验收司机）：睡 5 slice 等 server/client 双双挂队
/// （client(32) 先跑睡 send-wait、server 随后睡 E——block 钩子重推成边），醒
/// 来遍历 SLEEPQ 断言捐赠字段（server pi_inherited==32 且 eff==32；client 自身
/// eff==32）→ signal E 放行 → 打 `PI ok`（smoke 第 18 标记）→ exit。字段断言
/// 即机器关卡；「醒来冻结随行 + 4-3a 严格优先」的行为面交 ktest J 段与既有
/// POLICY 面（G 卡用例的延迟上界验收留正式关卡）。
extern "C" fn task_pi_probe(arg: usize) -> ! {
    use crate::syscall::{NR_CLOCK_READ, NR_OBJECT_SIGNAL, NR_THREAD_SLEEP};
    let h_ev = arg as u32;
    // SAFETY: 同 pi_server。
    let freq = berry_hal_aarch64::timer::cntfrq();
    let slice_ns = berry_hal_aarch64::timer::slice_cycles() * 1_000_000_000 / freq;
    let mut now: u64 = 0;
    // SAFETY: 同 pi_server。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "pi_probe: clock_read");
    assert_eq!(
        svc4(NR_THREAD_SLEEP as u64, now + 5 * slice_ns, 0, 0),
        0,
        "pi_probe: thread_sleep 5 slice（等双睡者挂队）"
    );
    // 断言捐赠图：server（睡 E）受捐 32；client（睡 endC:WRITABLE）自身 32。
    // 契约包络（复盘雷 2 残留诊断）：for_each_sleeper 须 IRQ 屏蔽窗内调用
    //（tick 超时摘队会动睡眠链接——见 sched.rs 契约注释）；thread_sleep 的
    // SVC eret 后 IRQ 已解蔽，故显式包络（ai_probe 同款）。S-2 E0 起包络
    // 升级 klock_enter/klock_exit（F36，草案 §2.3——锁窗等价口径，B16）。
    let (mut saw_server, mut saw_client) = (false, false);
    berry_hal_aarch64::kern_lock::klock_enter();
    berry_sched::for_each_sleeper(|t| {
        if t.name == b"pi_server" {
            saw_server = true;
            assert_eq!(t.pi_inherited, 32, "pi_probe: server 须受捐到 32");
            assert_eq!(t.prio_effective, 32, "pi_probe: server eff 须被抬到 32");
        }
        if t.name == b"pi_client" {
            saw_client = true;
            assert_eq!(t.prio_effective, 32, "pi_probe: client(donor) 自身 eff");
        }
    });
    berry_hal_aarch64::kern_lock::klock_exit();
    assert!(saw_server && saw_client, "pi_probe: 双睡眠者未同时在线（时序未达）");
    // 放行：signal E → server 醒（冻结 boost）→ recv 腾位 → client 醒。
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, h_ev as u64, 0, 1 << 35),
        0,
        "pi_probe: signal E 放行"
    );
    // S-4 4-2：双核窗标记行 PRINT_LOCK 收编（同 K BLOCK——裸打撕行面）。
    // 开机双模式 §9：按 PROD_FORM 门控到 ktest 形（生产形零新增串口行）。
    if !prod_form() {
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"I PI ok\n");
        });
    }
    berry_sched::exit_current()
}

/// 4-3b pi_client（prio 32，donor）：send×8 灌满 endS 队列（每条成功即
/// wake peer READABLE——无人等，无害）→ 第 9 条 -EBUSY → wait_one(endC,
/// WRITABLE, 100s 帽) 睡——**block 钩子触发 PI 全图重推**（server 尚未睡 E
/// 时无边；server 睡 E 的 block 重推才闭合边——两种时序都收敛到同一图）。
/// server recv 腾位唤醒后：补发一条须成功（腾位自证）→ exit。
extern "C" fn task_pi_client(arg: usize) -> ! {
    use crate::handle::ERR_BUSY;
    use crate::syscall::{NR_CHANNEL_SEND, NR_CLOCK_READ, NR_OBJECT_WAIT_ONE};
    let h_end_c = arg as u32;
    let msg = *b"PI!\0";
    let mut saw_full = false;
    for i in 0..9 {
        let r = svc6(NR_CHANNEL_SEND as u64, h_end_c as u64,
                     msg.as_ptr() as u64, 4, 0, 0, 0);
        if r == ERR_BUSY as i64 {
            saw_full = true; // 第 i+1 条撞满（i==8 为正常路径；早满也收敛）
            break;
        }
        assert_eq!(r, 0, "pi_client: send 第 {} 条", i + 1);
    }
    assert!(saw_full, "pi_client: 9 条未撞满（队列深 8——异常）");
    let mut now: u64 = 0;
    // SAFETY: 同 pi_server。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "pi_client: clock_read");
    let mut observed = 0u64;
    let pobs = core::ptr::addr_of_mut!(observed) as u64;
    assert_eq!(
        svc6(NR_OBJECT_WAIT_ONE as u64, h_end_c as u64,
             crate::handle::SIGNAL_WRITABLE, now + 100 * 1_000_000_000, pobs, 0, 0),
        0,
        "pi_client: wait WRITABLE（server recv 腾位唤醒）"
    );
    assert!(
        observed & crate::handle::SIGNAL_WRITABLE != 0,
        "pi_client: observed 须含 WRITABLE"
    );
    // 腾位自证：补发一条须成功。
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, h_end_c as u64, msg.as_ptr() as u64, 4, 0, 0, 0),
        0,
        "pi_client: 腾位后补发"
    );
    berry_sched::exit_current()
}

// ---- 4-3b 钩子发射口径验收（零命中唤醒不发睡眠队列钩子，2026-11-28）----
//
// 唤醒匹配扫过睡眠队列却没摘到人时，睡眠者集合没动、捐赠图没变——钩子不
// 发（与门清空即返同口径）。此前无条件发射：唤醒键所在的等待桶被别的等
// 待者占住（散列撞桶）或哨兵在队时，门放行的无等待者唤醒每次白付一遍 PI
// 全图重推（ai_demo 的 pong 每次往返有两次结构性零命中唤醒，撞桶的靴里
// 重推从每往返 3 趟涨到 5 趟；task_waker 的轮询环同理成风暴）。本臂把口径
// 钉成机器断言。

/// piwh 的不透明键 K1（W 帮手睡它）。撞桶唤醒键 K2 = K1 + 8 × [`PIWH_GAP`]
/// ——与 K1 同一个等待桶、键值不同。
static PIWH_KEY: u8 = 0;
/// K2 相对 K1 的字节偏移（boot 期按 `wait_bucket` 搜出后存入）。
static PIWH_GAP: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
/// 第 ④ 步转移随行句柄用的通道对：低 32 位发送端句柄、高 32 位接收端句柄。
static PIWH_CHAN: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// 第 ④ 步随消息转移的句柄（捐赠者通道对端 S——带转移权）。
static PIWH_CARRY: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// 转移通道接收端的 ObjRef 地址（慢路径两步里两个接收帮手睡它）。
static PIWH_RECV_OBJ: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
/// 哨兵帮手的收工旗（司机置位后摘它——没旗它醒来只能回睡）。
static PIWH_RELEASED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// W 帮手睡 K1 所等的用户位（登记见 [`USER_SIGNAL_BITS`]）。
const PIWH_BIT: u64 = 1 << 54;
/// 哨兵帮手在 WAIT_ANY 上所等的用户位（登记见 [`USER_SIGNAL_BITS`]）。
const PIWH_S_BIT: u64 = 1 << 55;

/// 帮手睡前后的 klock 包络（内核任务 block_current 须 IRQ 屏蔽——task_sleeper
/// 同款）；100 秒帽兜底，超时即断言自报名。
fn piwh_sleep(obj: usize, signals: u64) -> berry_sched::WakeReason {
    let deadline = berry_hal_aarch64::timer::cntvct() + 100 * berry_hal_aarch64::timer::cntfrq();
    berry_hal_aarch64::kern_lock::klock_enter();
    let r = berry_sched::block_current(obj, signals, deadline);
    berry_hal_aarch64::kern_lock::klock_exit();
    r
}

/// piwh 帮手 W：睡不透明键 K1 等用户位，被司机定向唤醒后即退。
extern "C" fn task_piwh_w(arg: usize) -> ! {
    let r = piwh_sleep(arg, PIWH_BIT);
    assert!(r == berry_sched::WakeReason::Signaled, "piwh_w: 醒因非 Signaled（司机未在帽内唤醒）");
    berry_sched::exit_current()
}

/// piwh 帮手 D（捐赠者）：睡通道端的 READABLE——重推门因此常开；被司机收尾
/// 唤醒后即退。基础优先级须大于零（优先级为零的睡眠者不算捐赠者）。
extern "C" fn task_piwh_d(arg: usize) -> ! {
    let r = piwh_sleep(arg, crate::handle::SIGNAL_READABLE);
    assert!(r == berry_sched::WakeReason::Signaled, "piwh_d: 醒因非 Signaled（司机未在帽内唤醒）");
    berry_sched::exit_current()
}

/// piwh 帮手 S（哨兵）：循环睡 WAIT_ANY 等用户位——醒来见收工旗才退。
extern "C" fn task_piwh_s(_arg: usize) -> ! {
    loop {
        let r = piwh_sleep(berry_sched::WAIT_ANY, PIWH_S_BIT);
        assert!(r == berry_sched::WakeReason::Signaled, "piwh_s: 醒因非 Signaled（司机未在帽内唤醒）");
        if PIWH_RELEASED.load(core::sync::atomic::Ordering::Relaxed) {
            break;
        }
    }
    berry_sched::exit_current()
}

/// piwh 帮手 R（两个同名实例）：睡转移通道接收端的 READABLE，被带件唤醒后
/// 即退。
extern "C" fn task_piwh_r(arg: usize) -> ! {
    let r = piwh_sleep(arg, crate::handle::SIGNAL_READABLE);
    assert!(r == berry_sched::WakeReason::Signaled, "piwh_r: 醒因非 Signaled（司机未在帽内唤醒）");
    berry_sched::exit_current()
}

/// piwh 司机。帮手的优先级（5）都压过司机（4）：严格优先下让出只让得动
/// 同级与更高级，帮手不压过司机就永远轮不上入睡。①②③ 每步在一个 IRQ 屏蔽
/// 窗内「读本核重推计数 → 唤醒 → 再读」，别处的睡眠队列变动插不进来，计数
/// 比对是精确等值（计数按核分计——对核的重推不混进来）：
/// ① `wake_matching(K2)`：与 K1 同桶、无匹配者——门因同桶等待者不清、扫描零
///    命中，重推计数不得变；
/// ② `wake_matching(K1)`：真摘到 W——计数加一；
/// ③ 哨兵在队：掩码为零的唤醒零命中——计数不变；带哨兵位的唤醒摘到哨兵——
///    计数加一。
/// ④ 句柄随消息转出发送者表、收进接收者表之后各重推一次（转移用的通道
///    没人等，两步里的唤醒恒零命中）；接收端上睡两个等待者时发送走慢路径
///    ——唤醒命中，重推只由唤醒链发一次，其后的接收零命中、补一次。④ 是
///    系统调用：体内为拷用户内存会短暂解蔽、尾部检查点可切任务，本核每拍的
///    超时扫描也会重推，所以 ④ 判「显式重推点恰发一次（命中臂恰零次）」加
///    「本核重推不少于一次」，不判全局精确值。
/// 前提逐条断言（两键同桶、帮手确实在队且等待字段如约、重推门开着、门对
/// 唤醒键不清），免得空过。全过打 `PIWH ok`。
extern "C" fn task_piwh(arg: usize) -> ! {
    use core::sync::atomic::Ordering::Relaxed;
    use crate::handle::SIGNAL_READABLE;
    let ec = arg;
    let k1 = core::ptr::addr_of!(PIWH_KEY) as usize;
    let k2 = k1 + 8 * PIWH_GAP.load(Relaxed);
    assert_eq!(
        berry_wqmatch::keyroute::wait_bucket(k1),
        berry_wqmatch::keyroute::wait_bucket(k2),
        "piwh: 两个键须落在同一个等待桶"
    );
    let slice = berry_hal_aarch64::timer::slice_cycles();

    /// SLEEPQ 上名为 `name`、等待字段恰为 (`obj`, `sig`) 的睡眠者个数。
    /// 调用契约同 [`berry_sched::for_each_sleeper`]（IRQ 屏蔽窗或锁窗内）。
    fn asleep(name: &'static [u8], obj: usize, sig: u64) -> usize {
        let mut hit = 0;
        berry_sched::for_each_sleeper(|t| {
            if t.name == name && t.wait_obj == obj && t.wait_signals == sig {
                hit += 1;
            }
        });
        hit
    }

    /// 等到 `pred` 成立：每轮在 klock 窗内读，读不中让出一拍；至多 4 个时间片。
    fn settle(slice: u64, mut pred: impl FnMut() -> bool) -> bool {
        let t0 = berry_hal_aarch64::timer::cntvct();
        loop {
            berry_hal_aarch64::kern_lock::klock_enter();
            let ok = pred();
            berry_hal_aarch64::kern_lock::klock_exit();
            if ok {
                return true;
            }
            if berry_hal_aarch64::timer::cntvct() - t0 > 4 * slice {
                return false;
            }
            berry_sched::yield_now();
        }
    }

    assert!(
        settle(slice, || {
            asleep(b"piwh_w", k1, PIWH_BIT) >= 1 && asleep(b"piwh_d", ec, SIGNAL_READABLE) >= 1
        }),
        "piwh: 两个帮手未在期限内入睡（时序未达）"
    );
    // ① 撞桶的零命中唤醒。
    berry_hal_aarch64::disable_irq();
    assert!(berry_sched::pi_recompute_needed(), "piwh: 重推门须开（捐赠者在队）");
    assert!(
        !berry_sched::wake_gate_clear(k2),
        "piwh: 同桶等待者在队，门对撞桶唤醒键须不清"
    );
    let c0 = crate::pi::recompute_count();
    let n = berry_sched::wake_matching(k2, PIWH_BIT);
    let c1 = crate::pi::recompute_count();
    berry_hal_aarch64::enable_irq();
    assert_eq!(n, 0, "piwh ①: 撞桶唤醒须零命中（W 等的是另一个键）");
    assert_eq!(c1, c0, "piwh ①: 零命中唤醒不得重推（睡眠者集合未动）");
    // ② 真摘到人。
    berry_hal_aarch64::disable_irq();
    let c0 = crate::pi::recompute_count();
    let n = berry_sched::wake_matching(k1, PIWH_BIT);
    let c1 = crate::pi::recompute_count();
    berry_hal_aarch64::enable_irq();
    assert_eq!(n, 1, "piwh ②: 定向唤醒须摘到 W");
    assert_eq!(c1, c0 + 1, "piwh ②: 真摘到人须重推一次");
    // ③ 哨兵在队的两形。哨兵只被带它所等的位的唤醒摘走，那个位全库只有本臂用
    // ——睡定之后到屏蔽窗之间没有别的写者，窗首复核即充分。
    berry_hal_aarch64::kern_lock::klock_enter();
    berry_sched::spawn_with(task_piwh_s, 0, b"piwh_s", 5);
    berry_hal_aarch64::kern_lock::klock_exit();
    assert!(
        settle(slice, || asleep(b"piwh_s", berry_sched::WAIT_ANY, PIWH_S_BIT) >= 1),
        "piwh: 哨兵帮手未在期限内入睡（时序未达）"
    );
    // 这一窗要读睡眠队列——须持 SQ：klock 包络（settle 与 ai_probe 同款）。
    berry_hal_aarch64::kern_lock::klock_enter();
    assert!(
        asleep(b"piwh_s", berry_sched::WAIT_ANY, PIWH_S_BIT) >= 1,
        "piwh: 哨兵帮手不在队（被别处摘走）"
    );
    assert!(!berry_sched::wake_gate_clear(k1), "piwh: 哨兵在队，门须不清");
    let c0 = crate::pi::recompute_count();
    let n = berry_sched::wake_matching(k1, 0);
    let c1 = crate::pi::recompute_count();
    assert_eq!(n, 0, "piwh ③: 掩码为零的唤醒须零命中");
    assert_eq!(c1, c0, "piwh ③: 零命中唤醒不得重推（哨兵在队同口径）");
    PIWH_RELEASED.store(true, Relaxed);
    let c2 = crate::pi::recompute_count();
    let n = berry_sched::wake_matching(k1, PIWH_S_BIT);
    let c3 = crate::pi::recompute_count();
    assert_eq!(n, 1, "piwh ③: 带哨兵位的唤醒须摘到哨兵");
    assert_eq!(c3, c2 + 1, "piwh ③: 摘到哨兵须重推一次");
    berry_hal_aarch64::kern_lock::klock_exit();
    // ④ 句柄随消息转移后的重推：转出与收进两步自己发（零命中唤醒不再顺带
    // 重推）。转移用的通道对没人等，两步里的唤醒恒零命中——显式重推点各恰发一次。
    let (hm0, hm1) = {
        let packed = PIWH_CHAN.load(Relaxed);
        (packed as u32, (packed >> 32) as u32)
    };
    let carry = PIWH_CARRY.load(Relaxed);
    let mut byte = *b"PIWH";
    let (mut n, mut nh): (u64, u64) = (4, 1);
    let mut got = [0u32; 1];
    berry_hal_aarch64::disable_irq();
    let t0 = crate::pi::transfer_recompute_count();
    let c0 = crate::pi::recompute_count();
    let r = svc6(
        crate::syscall::NR_CHANNEL_SEND as u64,
        hm0 as u64,
        byte.as_ptr() as u64,
        4,
        core::ptr::addr_of!(carry) as u64,
        1,
        0,
    );
    let t1 = crate::pi::transfer_recompute_count();
    let c1 = crate::pi::recompute_count();
    berry_hal_aarch64::enable_irq();
    assert_eq!(r, 0, "piwh ④: 带随行句柄的发送须成功");
    assert_eq!(t1, t0 + 1, "piwh ④: 句柄转出、唤醒零命中——显式重推点须恰发一次");
    assert!(c1 >= c0 + 1, "piwh ④: 句柄转出发送者表后本核须重推");
    berry_hal_aarch64::disable_irq();
    let t0 = crate::pi::transfer_recompute_count();
    let c0 = crate::pi::recompute_count();
    let r = svc6(
        crate::syscall::NR_CHANNEL_RECV as u64,
        hm1 as u64,
        byte.as_mut_ptr() as u64,
        core::ptr::addr_of_mut!(n) as u64,
        got.as_mut_ptr() as u64,
        core::ptr::addr_of_mut!(nh) as u64,
        0,
    );
    let t1 = crate::pi::transfer_recompute_count();
    let c1 = crate::pi::recompute_count();
    berry_hal_aarch64::enable_irq();
    assert_eq!(r, 0, "piwh ④: 接收须成功");
    assert_eq!((n, nh), (4, 1), "piwh ④: 载荷与随行句柄数须原样到达");
    assert_ne!(got[0], 0, "piwh ④: 随行句柄须以新值落进接收者表");
    assert_eq!(t1, t0 + 1, "piwh ④: 句柄收进、唤醒零命中——显式重推点须恰发一次");
    assert!(c1 >= c0 + 1, "piwh ④: 句柄收进接收者表后本核须重推");
    // ④ 的续：慢路径。接收端上先睡两个等 READABLE 的帮手——匹配者不止一
    // 个，发送走不了定点唤醒的快路径。带随行句柄发送时唤醒命中，重推只由
    // 唤醒链发一次（句柄已交出，那一趟看到的已是交出后的表）；随后的接收
    // 把句柄收回表，收尾唤醒零命中，补一次。
    let recv_obj = PIWH_RECV_OBJ.load(Relaxed);
    berry_hal_aarch64::kern_lock::klock_enter();
    berry_sched::spawn_with(task_piwh_r, recv_obj, b"piwh_r", 5);
    berry_sched::spawn_with(task_piwh_r, recv_obj, b"piwh_r", 5);
    berry_hal_aarch64::kern_lock::klock_exit();
    assert!(
        settle(slice, || asleep(b"piwh_r", recv_obj, SIGNAL_READABLE) == 2),
        "piwh: 两个接收帮手未在期限内入睡（时序未达）"
    );
    let carry = got[0];
    berry_hal_aarch64::disable_irq();
    let t0 = crate::pi::transfer_recompute_count();
    let c0 = crate::pi::recompute_count();
    let r = svc6(
        crate::syscall::NR_CHANNEL_SEND as u64,
        hm0 as u64,
        byte.as_ptr() as u64,
        4,
        core::ptr::addr_of!(carry) as u64,
        1,
        0,
    );
    let t1 = crate::pi::transfer_recompute_count();
    let c1 = crate::pi::recompute_count();
    berry_hal_aarch64::enable_irq();
    assert_eq!(r, 0, "piwh ④: 慢路径带随行句柄的发送须成功");
    assert_eq!(t1, t0, "piwh ④: 唤醒命中的带件发送——显式重推点不得再发");
    assert!(c1 >= c0 + 1, "piwh ④: 唤醒命中的带件发送须由唤醒链重推");
    // 这一步走批量接收（一次一条）：批量路径的「随行句柄入表后收尾零命中补
    // 重推」摊到批尾一次，同样只许一趟。槽距 304 字节 = 头 16 字节（载荷长度
    // 与随行句柄数两个出参）+ 载荷 256 字节 + 句柄值 32 字节。
    let mut slot = [0u64; 38];
    let mut n2: u64 = 0;
    berry_hal_aarch64::disable_irq();
    let t0 = crate::pi::transfer_recompute_count();
    let c0 = crate::pi::recompute_count();
    let r = svc6(
        crate::syscall::NR_CHANNEL_RECV_N as u64,
        hm1 as u64,
        slot.as_mut_ptr() as u64,
        1,
        core::ptr::addr_of_mut!(n2) as u64,
        0,
        0,
    );
    let t1 = crate::pi::transfer_recompute_count();
    let c1 = crate::pi::recompute_count();
    berry_hal_aarch64::enable_irq();
    assert_eq!(r, 0, "piwh ④: 慢路径之后的批量接收须成功");
    assert_eq!(n2, 1, "piwh ④: 批量接收须实收一条");
    assert_eq!((slot[0], slot[1]), (4, 1), "piwh ④: 批量接收须原样到达");
    let got2 = (slot[34] & 0xFFFF_FFFF) as u32;
    assert_ne!(got2, 0, "piwh ④: 批量收回的随行句柄须以新值落表");
    assert_eq!(t1, t0 + 1, "piwh ④: 批量收进、唤醒零命中——显式重推点须恰发一次");
    assert!(c1 >= c0 + 1, "piwh ④: 慢路径之后的批量接收本核须重推");
    // 收尾：放行捐赠者帮手。
    berry_hal_aarch64::disable_irq();
    let n = berry_sched::wake_matching(ec, SIGNAL_READABLE);
    berry_hal_aarch64::enable_irq();
    assert_eq!(n, 1, "piwh: 收尾须摘到捐赠者帮手");
    // S-4 4-2：双核窗标记行 PRINT_LOCK 收编（同 K BLOCK——裸打撕行面）。
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"PIWH ok\n");
    });
    berry_sched::exit_current()
}

// ---- 4-5a console 服务（首个服务循环，`IPC设计.md` Phase 4 拆步表 4-5 前半）----

/// console 已落串口字节数——4-5a 起 watchdog 金丝雀（替 0xFF 调试槽的
/// USER_PUTCNT：打印异步化后「发出」与「落串口」分离，活证取**服务侧**计数）。
static CONSOLE_DRAINED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// 读 console 服务排水计数（watchdog 用）。
pub fn console_drained() -> u64 {
    CONSOLE_DRAINED.load(core::sync::atomic::Ordering::Relaxed)
}

/// console 批量写冲刷（P1）：单 PRINT_LOCK 锁窗把 stage 整段（一次 drain
/// 突发多条消息的拼接）落串口——**n 条消息 = 1 次锁取放**（原逐条 n 次 =
/// n 个争用点；3-1a 判例刀只做到单条原子，本面把粒度升到整突发）。TX 走
/// `uart_write_txff`（写 DR 前查 FR.TXFF——QEMU 宽容、真机不可丢字节；
/// `uart_putc` 本体不动）。CONSOLE_DRAINED 按整段一次累加（Relaxed 纯计数，
/// 逐字节 fetch_add 的等价收敛——watchdog 金丝雀只看跨轮递增）。slen 归零。
fn console_stage_flush(stage: &mut [u8], slen: &mut usize) {
    if *slen == 0 {
        return; // 空段不取锁（心跳轮空转零扰动）
    }
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart::uart_write_txff(&stage[..*slen]);
        CONSOLE_DRAINED.fetch_add(*slen as u64, core::sync::atomic::Ordering::Relaxed);
    });
    *slen = 0;
}

// ---- P5 A-1：console 输入面（内核 RX 中断的等待/消费侧）----

/// RX Event 的用户位（占用登记见 [`USER_SIGNAL_BITS`]——1<<32..1<<38 已满，
/// 顺延 1<<39）。IRQ 侧置位（`rx_irq_notify`）、console 侧包络内清位
/// （`rx_ev_clear`）。
const RX_EV_BIT: u64 = 1 << 39;

/// RX Event handle 静态传递槽（console 任务读；spawn arg 已满走静态槽——
/// INTENT_H 同款惯例；写点 = boot 接线段，先于一切任务）。
static mut RX_EV_H: u32 = 0;
/// RX Event 的 ObjRef（`rx_irq_notify` 置位 / `rx_ev_clear` 清位共用；boot
/// 写入后不变，boot 侧 retain 钉住永不 release——IRQ 语境无 UAF 面）。
static mut RX_EV_REF: Option<core::ptr::NonNull<handle::ObjRef>> = None;

/// 读 RX Event handle 静态槽（console 任务侧）。
fn rx_ev_h() -> u32 {
    // SAFETY: 只读；全部写点先于任务启动（boot 顺序）。
    unsafe { *core::ptr::addr_of!(RX_EV_H) }
}

/// bsh stdin 发端（endK2）handle 静态槽（console 任务读；spawn arg 已满走
/// 静态槽——RX_EV_H 同款惯例；写点 = boot 接线段，先于一切任务）。P5 A-2。
static mut BSH_IN_H: u32 = 0;
static DESKTOP_KEY_TX: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 读 endK2 handle 静态槽（console 任务侧）。
fn bsh_in_h() -> u32 {
    // SAFETY: 只读；全部写点先于任务启动（boot 顺序）。
    unsafe { *core::ptr::addr_of!(BSH_IN_H) }
}

/// fb 上屏管道 console 端（endK_fb）handle 静态槽（console 任务读；spawn
/// arg 已满走静态槽——RX_EV_H/BSH_IN_H 同款惯例；写点 = boot fb 授能块，
/// 先于一切任务；0 = 非 EFI-GOP 路（-kernel 五跑零插表），console 跳过
/// fan-out）。GUI-1 段②。
static mut FB_PIPE_H: u32 = 0;

/// 读 endK_fb handle 静态槽（console 任务侧）。
fn fb_pipe_h() -> u32 {
    // SAFETY: 只读；全部写点先于任务启动（boot 顺序）。
    unsafe { *core::ptr::addr_of!(FB_PIPE_H) }
}

// ---- sim-S1：UART1 注入面静态槽（task_simcon 等待/消费侧——
// `docs/sim设备通道与契约设计-v1.1.md` §4）----
//
// console 输入面三件套全套镜像（RX_EV_BIT/RX_EV_H/RX_EV_REF 同形）：IRQ 侧
// 置位（`uart1_notify`）、simcon 消费包络内清位（`uart1_ev_clear`）。差异两
// 点：①唤醒记账与 UART0 **归并不拆**（`wake.rs src_of` 同 U 类——per-UART
// 粒度归 0x84 telemetry_open 终身面，设计文档 §3 裁决）；②多一对通道槽
// （`SIM_TX_H` 帧 SEND / `SIM_ACK_H` 回执 RECV——spawn arg=0，handle 全走
// 静态槽，RX_EV_H/BSH_IN_H 惯例）。

/// sim-S1 在席门键：fw_cfg 具名文件 `opt/berry/simdev`（LAT_PROBE_NAME 同款
/// `opt/berry/` 命名空间——justfile 配方同一行配第二 `-serial` 与此键，键在
/// = UART1 设备在席的拓扑真值）。值本身不消费（在席即门开）。
const SIM_DEV_KEY: &str = "opt/berry/simdev";

/// UART1 RX Event 的用户位：与 `RT_EV_BIT`、`AM2B_PARTIAL_BIT` 同为 `1 << 40`
///（位空间按对象隔离——另一 Event 对象），登记见 `USER_SIGNAL_BITS` 的 1 << 40 行。
const UART1_EV_BIT: u64 = 1 << 40;

/// UART1 RX Event handle 静态槽（task_simcon 读；写点 = boot sim 接线段，
/// 先于一切任务）。
static mut UART1_EV_H: u32 = 0;
/// UART1 RX Event 的 ObjRef（`uart1_notify` 置位 / `uart1_ev_clear` 清位共用；
/// boot 写入后不变 + retain 钉住永不 release——RX_EV_REF 同款双保险）。
static mut UART1_EV_REF: Option<core::ptr::NonNull<handle::ObjRef>> = None;

/// 读 UART1 RX Event handle 静态槽（task_simcon 侧）。
fn uart1_ev_h() -> u32 {
    // SAFETY: 只读；全部写点先于任务启动（boot 顺序）。
    unsafe { *core::ptr::addr_of!(UART1_EV_H) }
}

/// sim 帧通道 simcon 发端 handle 静态槽（UART1 排水 → simbattery）。
static mut SIM_TX_H: u32 = 0;
/// sim 回执通道 simcon 收端 handle 静态槽（simbattery ACK → UART1 TX 回写）。
static mut SIM_ACK_H: u32 = 0;

/// 读 SIM_TX_H 静态槽（task_simcon 侧）。
fn sim_tx_h() -> u32 {
    // SAFETY: 只读；写点先于任务启动。
    unsafe { *core::ptr::addr_of!(SIM_TX_H) }
}

/// 读 SIM_ACK_H 静态槽（task_simcon 侧）。
fn sim_ack_h() -> u32 {
    // SAFETY: 只读；写点先于任务启动。
    unsafe { *core::ptr::addr_of!(SIM_ACK_H) }
}

/// 「UART1 RX 到数据」通知（HAL `exception_irq` PL1_RX 臂 → `uart::uart1_rx`
/// 经槽调；`rx_irq_notify` 逐句同形——IRQ 上下文 PSTATE.I=1、pre-EOI）。到达
/// 记账归 `WAKE_SRC_UART_RX`（与 UART0 归并口径）→ SQ 窗内置位 + `wake_
/// matching_locked`（义务③写位+扫描同窗）→ n=0 记 no_waiter → 回报 n>0
/// （检查点决策在 trap.rs PL1_RX 臂 EOIR 后——本槽不切，EOIR 饿死防线）。
unsafe extern "C" fn uart1_notify() -> bool {
    // SAFETY: IRQ 上下文（单核屏蔽窗串行）；UART1_EV_REF boot 后不变。
    let p = unsafe { *core::ptr::addr_of!(UART1_EV_REF) }
        .expect("uart1_notify: UART1_EV_REF 未初始化（boot 接线缺失）");
    // sim-S1：与 UART0 同源归并记账（per-UART 拆分归 v2 0x84 遥测面）。
    crate::telemetry::note_irq_arrival(
        berry_hal_aarch64::wake_gen::WAKE_SRC_UART_RX,
        berry_hal_aarch64::timer::cntvct(),
    );
    unsafe {
        // 写位+扫描同窗（c-2b slice 4 自锁面；KL 外层包络剥除后的纯 SQ 单锁窗）。
        let sq_phys = berry_sched::sq_lock(); // 位感知退化形（c-2c slice 2a）
        if let Some(ev) = (*p.as_ptr()).obj.as_event_mut() {
            ev.signal(0, UART1_EV_BIT);
        }
        let n = berry_sched::wake_matching_locked(p.as_ptr() as usize, UART1_EV_BIT);
        berry_sched::sq_unlock(sq_phys);
        if n == 0 {
            crate::telemetry::note_irq_no_waiter(berry_hal_aarch64::wake_gen::WAKE_SRC_UART_RX);
        }
        // 只回报不检查点（F1 定谳——检查点在 trap 臂 EOIR 后）。
        n > 0
    }
}

/// 「PL061 电源键到达」通知（HAL `exception_irq` SPI39 臂 → `pl061::power_
/// key_irq` 经槽调；调用语境与 [`uart1_notify`] 同：IRQ 上下文 PSTATE.I=1、
/// pre-EOI——ICR 去活在槽调用方已完成）。v1 无主 IRQ 正向对照（A4②）：
/// 电源管理服务 v2 才落，**恒无等待者/恒无唤醒**——无 Event 置位、无
/// wake_matching，只做双台账：到达 `note_irq_arrival`（POWER_KEY，IRQ 级）
/// + no_waiter `note_irq_no_waiter`（结构性无主——每次到达都记，与
/// uart1_notify 的「n==0 才记」语义不同）；回报恒 false（trap 臂无
/// woke-检查点面）。标记行 `PWRKEY unowned n=` 的数值**读自 telemetry
/// no_waiter 台账**（记账为 unowned 的验收本体——telemetry 被拆/漏记时
/// n=0 直红，本地计数器会让变异假绿，审查裁决改源）。打印门 = trap.rs
/// 未知臂同款 preempt_count 门（count>0 = 被打断者可能在 PRINT_LOCK 窗
/// 内，裸取 = 同核自旋等不可运行者自死锁——只记账让位；QMP 重注入可补拍
/// 标记行，台账不丢）。
unsafe extern "C" fn pl061_notify() -> bool {
    crate::telemetry::note_irq_arrival(
        berry_hal_aarch64::wake_gen::WAKE_SRC_POWER_KEY,
        berry_hal_aarch64::timer::cntvct(),
    );
    crate::telemetry::note_irq_no_waiter(berry_hal_aarch64::wake_gen::WAKE_SRC_POWER_KEY);
    let in_preempt_window = berry_hal_aarch64::smp::preempt_count_slot()
        .map_or(false, |c| c.load(core::sync::atomic::Ordering::Relaxed) > 0);
    if !in_preempt_window {
        let n = crate::telemetry::wake_src_snapshot(
            berry_hal_aarch64::wake_gen::WAKE_SRC_POWER_KEY,
        )
        .no_waiter;
        berry_hal_aarch64::kern_lock::print_lock();
        berry_hal_aarch64::uart_puts(b"PWRKEY unowned n=");
        berry_hal_aarch64::uart_put_dec(n);
        berry_hal_aarch64::uart_puts(b"\n");
        berry_hal_aarch64::kern_lock::print_unlock();
    }
    false
}

/// 清 UART1 RX Event 位（task_simcon 消费包络内调；`rx_ev_clear` 同形——
/// IRQ 在包络内被屏蔽，位只可能在包络外被置，置后下轮 poll-first 必命中）。
///
/// # Safety
/// 须在 `disable_irq` 包络内调（与 UART1 RX IRQ 生产者串行）；引用不变。
unsafe fn uart1_ev_clear() {
    // SAFETY: 调用方保证屏蔽包络 + 引用不变。
    let p = unsafe { *core::ptr::addr_of!(UART1_EV_REF) }
        .expect("uart1_ev_clear: UART1_EV_REF 未初始化");
    unsafe {
        if let Some(ev) = (*p.as_ptr()).obj.as_event_mut() {
            ev.signal(UART1_EV_BIT, 0);
        }
    }
}

/// 刀1：CNTV tick 槽计数包装（HAL `exception_irq` CNTV 臂经 `irq_dispatch`
/// 槽调，post-EOIR）。先记 TIMER 到达 + 派发戳（`last_ack_ts` = 槽派发点
/// ——post-EOI 语义；per-source 记账面见 `telemetry::WAKE_SRC_TABLE`）再转
/// [`berry_sched::on_irq_tick`]。IRQ 语境纪律：零分配、纯原子，槽原语义
/// 零漂移。
unsafe extern "C" fn irq_tick_acct(tf: &mut berry_hal_aarch64::trap::TrapFrame) {
    crate::telemetry::note_irq_arrival(
        berry_hal_aarch64::wake_gen::WAKE_SRC_TIMER,
        berry_hal_aarch64::timer::cntvct(),
    );
    // SAFETY: IRQ 上下文（PSTATE.I=1，post-EOIR）；统一架构tick入口。
    unsafe { berry_sched::scheduler_tick_entry(tf) }
    // K4：SCMI DVFS——tick 只算 pending（闸门关零成本；SMC 不在 IRQ 里发）。
    crate::scmi_exec::dvfs_tick_hook(berry_hal_aarch64::timer::ticks_to_ns(berry_hal_aarch64::timer::cntvct()));
}

/// tick ABI 双签名编译期钉板：帧无关入口恒为 `unsafe extern "C" fn()`——x86
/// `sched_hal::on_tick_boundary` 的接线目标；本函数消费的帧形入口与之同体
///（都落 `on_irq_tick_inner`），两条入口只在是否携带架构帧类型上分叉。
const _: unsafe extern "C" fn() = berry_sched::scheduler_tick_entry_bare;

/// 「RX 到数据」通知（HAL `exception_irq` → `uart::rx_irq` 经槽调；IRQ 上下文
/// PSTATE.I=1）。置位 RX Event（用户半位）+ `wake_matching`（匹配键 = ObjRef
/// 地址，同 4-1 `sys_object_signal` 唤醒路径；console 的 wait_many 挂
/// WAIT_ANY 哨兵——任何非零 set 命中，醒来重验定夺）。**G3-2（P-B
/// preempt-on-wake IRQ 面；修复批 F1 改版）**：v1「不立即抢占（醒者等
/// tick/yield，交互延迟 ≤ 1 slice）」退役——本槽做**唤醒 + 回报**：置位 +
/// SQ 窗内 wake_matching（同窗契约不变），**返回「是否唤醒」**（n>0）；
/// 直切检查点**不在本槽**（挪 trap.rs PL011_RX 臂 `gic::end` 之后——
/// ack↔EOIR 之间切换 = context_switch 不归 ⇒ EOIR 无限推迟 ⇒ SPI33 保持
/// active 钉 RPR ⇒ 同级 CNTV 发不出（EOIR 饿死，trap.rs Bug 1 立法）；
/// tick/SGI 臂 dispatch 全 post-EOIR 才是真同形先例，f4 F1 定谳）。检查点
/// 语义不变：严格更高 eff 才切、IRQ 上下文 PSTATE.I=1 天然满足切换原语
/// 屏蔽窗契约、count>0 禁切窗自豁免、探峰取 RQ 在 SQ 窗外独立窗正序。
/// n=0（键入无等待者）回报 false 不探。写
/// Event 与遥测环同纪律：零分配、纯指针写字段。S-3c c-2b slice 4 起位写+
/// 扫描同 **SQ 窗**（`wake_matching_locked`——义务③「写位+扫描同窗」的
/// IRQ 生产者面，F-L2 不可重入立法）；3-1b 起 KL 外层包络剥除（E27 退役）
/// ——本面 = 纯 SQ 独立单锁窗。
unsafe extern "C" fn rx_irq_notify() -> bool {
    // SAFETY: IRQ 上下文（单核屏蔽窗串行）；RX_EV_REF boot 后不变。
    let p = unsafe { *core::ptr::addr_of!(RX_EV_REF) }
        .expect("rx_irq_notify: RX_EV_REF 未初始化（boot 接线缺失）");
    // 刀1：UART_RX 到达记账（pre-EOI 到达戳——本槽在 uart::rx_irq 内、
    // gic::end 之前跑；post-EOI ack 接力精化归 v2，设计文档演进节）。
    crate::telemetry::note_irq_arrival(
        berry_hal_aarch64::wake_gen::WAKE_SRC_UART_RX,
        berry_hal_aarch64::timer::cntvct(),
    );
    unsafe {
        // c-2b slice 4（自锁面第三处，F-L2 + 义务③ IRQ 面）：**写位+扫描
        // 同窗**——Event 位写与 SLEEPQ 扫描摘队在同一 SQ 窗内原子（分段后
        // 「位已置而队上无等待者」窗口 = 丢唤醒面；消费者 poll-first +
        // rx_ev_clear 豁免位协议不变）。持窗版 wake_matching_locked 不再
        // 自取 SQ（不可重入）；3-1b 起 KL 不再外层包络（终态 KL 最内，
        // SQ 独立窗即终态形）。
        let sq_phys = berry_sched::sq_lock(); // 位感知退化形（c-2c slice 2a）
        if let Some(ev) = (*p.as_ptr()).obj.as_event_mut() {
            ev.signal(0, RX_EV_BIT);
        }
        let n = berry_sched::wake_matching_locked(p.as_ptr() as usize, RX_EV_BIT);
        berry_sched::sq_unlock(sq_phys);
        // 刀1：n=0 = 到达无等待者（console 醒-再睡窗内到达的良性竞态——位
        // 已置、下轮 poll-first 必命中，无丢唤醒；计数 + sticky，不设门禁）。
        if n == 0 {
            crate::telemetry::note_irq_no_waiter(berry_hal_aarch64::wake_gen::WAKE_SRC_UART_RX);
        }
        // G3-2 修复批（F1）：本槽只回报，不检查点——SQ 窗内禁切换（义务③
        // 「写位+扫描同窗」契约不破）且检查点须在 trap 臂 EOIR 之后（EOIR
        // 饿死防线，详见函数头注）。n=0 = 无唤醒诉求，false 不探。
        n > 0
    }
}

/// 清 RX Event 位（console 消费包络内调）。位由 IRQ 置、由消费侧清——与
/// waiter U4 握手位同款「专用位 + 豁免清位」模式：早到/晚到任意相位皆成立
/// （IRQ 在包络内被屏蔽，位只可能在包络外被置——置后 console 下轮 wait 的
/// poll-first 必命中，无丢唤醒）。
///
/// # Safety
/// 须在 `disable_irq` 包络内调（与 RX IRQ 生产者串行）；RX_EV_REF 不变。
unsafe fn rx_ev_clear() {
    // SAFETY: 调用方保证屏蔽包络 + 引用不变。
    let p = unsafe { *core::ptr::addr_of!(RX_EV_REF) }
        .expect("rx_ev_clear: RX_EV_REF 未初始化");
    unsafe {
        if let Some(ev) = (*p.as_ptr()).obj.as_event_mut() {
            ev.signal(RX_EV_BIT, 0);
        }
    }
}

// ---- AM-2b（2026-11-08 提案候选①·主会话六裁决）：系统压力 Event 出口。
// 阈值判据/惰性翻卷在 telemetry 窗口聚合块（提案 §二）；本块 = 位定义 +
// ObjRef 静态槽 + 跨阈置位回调。写者语境 = dpg 探针 note 点的**内核任务
// 语境**（KL 窗内 SQ 嵌套 = dpg.rs `wake_matching` 同构）——免 event.rs
// 非 SVC 写者修约（裁决④）。complete 位（1<<41）登记预留不置位（裁决②，
// 登记面 = tools/abi.toml [[signal]] 注记区）。----

/// 压力 Event 的 partial 跨阈位（1<<40，裁决③；complete 预留 1<<41 不落
/// 常量——本刀只登记不置位）。内核占用用户位的位值登记面 = `USER_SIGNAL_BITS`
/// 表（防撞单源）；abi.toml 的 AM-2b 注记块只述语义与消费协议。位空间按
/// 对象隔离：与 UART1_EV_BIT（1<<40·另一 Event 对象）同位互不清位，
/// wait_one 互不唤醒；wait_many 哨兵等待者按请求位并集命中任意对象的同位
/// 置位，醒后重验归调用方——登记语义 = 内核写者在席公示，非全局排他。
const AM2B_PARTIAL_BIT: u64 = 1 << 40;

/// partial 窗口长初值 70ms（裁决②【推，实测定标】——boot 期按 CNTFRQ
/// 换算周期数，TCG 频偏禁编译期常量；complete 700ms 同式随 waiter 深度
/// 跟踪后置）。
const AM2B_WIN_MS: u64 = 70;

/// 压力 Event 的 ObjRef（`pressure_partial_cross` 置位用；boot 写入后
/// 不变 + retain 钉住永不 release——RX_EV_REF 同款双保险）。
static mut PRESSURE_EV_REF: Option<core::ptr::NonNull<handle::ObjRef>> = None;

/// AM-2b：partial 跨阈出口（telemetry `dpg_stall_fold` 的跨阈回调）。
/// `rx_irq_notify` 形先例（:2653-2658）：写位 + 扫描同 SQ 窗（义务③「写
/// 位+扫描同窗」）；非 IRQ 到达**不记** WAKE_SRC 台账；n=0（am 未成形无
/// 等待者）静默——位已置，消费者 poll-first 必命中。complete 位不置。
fn pressure_partial_cross() {
    // SAFETY: 只读；boot 写点先于一切 dpg 计值点（boot 顺序）。
    let p = unsafe { *core::ptr::addr_of!(PRESSURE_EV_REF) }
        .expect("am2b: PRESSURE_EV_REF 未初始化（boot 接线缺失）");
    let sq_phys = berry_sched::sq_lock();
    // SAFETY: retain 钉住 + boot 后不变（RX_EV_REF 口径）。
    unsafe {
        if let Some(ev) = (*p.as_ptr()).obj.as_event_mut() {
            ev.signal(0, AM2B_PARTIAL_BIT);
        }
        let _n = berry_sched::wake_matching_locked(p.as_ptr() as usize, AM2B_PARTIAL_BIT);
    }
    berry_sched::sq_unlock(sq_phys);
}

/// 读压力 Event 当前位掩码（ktest 直读面——`object_wait_one` 的 poll-first
/// 同源读；ktest 在 sched::init 前跑不能睡，走直读〔任务书步骤⑤〕）。
pub(crate) fn am2b_pressure_bits() -> u64 {
    // SAFETY: 只读；boot 写点先于 ktest::run。
    let p = unsafe { *core::ptr::addr_of!(PRESSURE_EV_REF) }
        .expect("am2b_pressure_bits: PRESSURE_EV_REF 未初始化");
    // SAFETY: 同上（retain 钉住 + 类型恒 Event）。
    unsafe { (*p.as_ptr()).obj.as_event_mut().map(|e| e.load()).unwrap_or(0) }
}

/// ktest 期压力 Event 的 SVC 面 handle（bootstrap 表插取——E3h「VMO 经
/// bootstrap 表插取」同款惯例。**boot 期不预插**：ktest 前序测试（WAKEP
/// 清场）会 drain bootstrap 表作废槽位（实踩）；retain 一枚随 insert_ref
/// 移交（handle.rs「接管既有令牌」契约），测毕 close 归还）。
pub(crate) fn am2b_pressure_ktest_handle() -> u32 {
    // SAFETY: 只读；boot 写点先于 ktest::run。
    let p = unsafe { *core::ptr::addr_of!(PRESSURE_EV_REF) }
        .expect("am2b: PRESSURE_EV_REF 未初始化（boot 接线缺失）");
    // SAFETY: retain 后随 insert_ref 移交（在表、类型 Event、retain 钉住）。
    unsafe {
        (*p.as_ptr()).retain();
        crate::syscall::bootstrap_table()
            .insert_ref(p, handle::RIGHT_SIGNAL)
            .expect("am2b: 压力 Event ktest 插取进 bootstrap 表")
    }
}

/// 读 partial 位常量（ktest 断言位值 = 裁决③的 1<<40）。
pub(crate) fn am2b_partial_bit() -> u64 {
    AM2B_PARTIAL_BIT
}

// ---- P5 v0.5：console mini-readline（历史环 + 召回 + Ctrl-U）——**C-4 已
// 退役**：行编辑归属下沉 bsh（Tab 补全需 rootfs/fs 知识——用户态；P5 留档
// 的「编辑会话归属」裁定兑现，`docs/shell设计-v1.3.md` §2.4）。内核删历史环/ESC 状态机/
// 退格/Ctrl-U/echo 全套约 150 行，console 退化 = 逐字节透传 bsh + 原始行
// 观察 + 本端 drain——见 [`task_console`]。编辑器等价实现（std 版 + Tab
// 补全）在 user/bins/bsh/src/editor.rs，语义逐字对齐本版（历史环 8 条
// newest-first、非空且≠newest 才入环、usize::MAX=live 游标、浏览态编辑
// 已载入行、下翻到 live 清草稿、ESC 状态机三分支含非 final 复位落下）。----


/// 4-5a console 服务任务：**首个服务循环**——wait_many [endK:READABLE, 哑
/// Event:1<<32]（任一命中；10s 心跳帽，空等超时非错误、回环重等）→ drain
/// recv 排空本端队列 → P1 批量 UART（整突发单 PRINT_LOCK 锁窗 + TXFF 查，
/// [`console_stage_flush`]) + 计数。全真 SVC 链（EL1 入口与 EL0 同权，
/// 3-1）；消息纯字节、不携带 handle（recv cap 0）。opt-out 通道 = 固定优先级
/// 系统服务（recv 不结算 intent 借入——4-3c 五件套之 4 的常驻消费面）。
///
/// **为何 wait_many 而非 wait_one(endK)**：多对象等待者挂 WAIT_ANY 哨兵 →
/// `pi::donor_edge` 返回 None（4-2b「v2 收口」）——console 退出 v1 PI donor
/// 面，否则（共享内核侧表的受捐粒度下）它把受捐额级联给全体持发端用户、
/// 冻结 boost + 4-3a 严格优先 = 永不入睡任务的饥饿死锁（见 boot spawn 处
/// 完整因果链）。哑 Event 永不 signal → 命中必 idx∈{0,2}（idx==1 即自陷被
/// watchdog 错杀断言拦下）。console 是常驻服务**不退出**（与 sleeper/waker
/// 等验收任务不同）；4-5b svcmgr 落地后用户态服务与此同构。
///
/// **P5 A-1 / C-4 输入面**：wait_many 扩第三项 [RX Event:1<<39]——内核 RX
/// 中断（SPI 33）drain UART FIFO 进 HAL 静态环后经通知槽置位唤醒本任务。消费 =
/// `disable_irq` 包络内 `rx_pop_all`（搬空环）+ `rx_ev_clear`（清位）——
/// 「位 0 ⟺ 环空」不变量在包络内闭环（包络内**无 SVC/阻塞**：屏蔽窗内切走
/// 是违约）。原始行观察（可打印序列、\n/\r 断行）仅供 token 判定：首条恰为
/// `rx` 的行直接 uart 打 `RX ok n=… lost=… fdrop=`（smoke 标记，**直接
/// uart 打**——console 自己就是排水者，不能再给自己发消息）。
///
/// **P5 A-2 / C-4 交互面**：wait_many 再扩第四项 [endK2:WRITABLE]（bsh
/// stdin 发端；队列腾位即吸收环排水窗）。**C-4 起逐字节透传**：编辑归属
/// 下沉 bsh（echo/退格/历史/Tab 补全全在 bsh——console 无 rootfs/fs 知识，
/// 微内核纪律），console 对每个收到的字节（含 \n/\r/DEL/ESC 序列字节）
/// `send(endK2)` 一条 1B 消息。**C-4r 吸收环（回归修复，2026-10-28）**：
/// 首版单字节 pending 的吸收面只有「8 深队列 + 1B」≈ 4.5s 打字流——bsh
/// 忙窗（`run fail` spawn+reap 数秒，TCG 宿主高载更长）内后续字节被覆盖
/// 丢弃（smoke RX 相段 d 零间歇三行注入实录两连败，f42t 缺失；`pop_all`
/// 突发多字节更只存活末字节——循环内零发送尝试）。修法 = 128B 字节级 FIFO
/// 环（纯缓冲，console 仍无行/编辑语义——归属裁定不破）：环满丢新计数
/// `fdrop=`（bsh 缺席/死面诊断位，128B ≈ 64s 打字流，健康路径恒 0）。
/// token 行也照常透传（bsh 收 `rx\n` 走 not found 应答——编辑归属下沉后
/// console 无「吞行」语义，转发面无条件字节级）。n=4 仍 wait_many（WAIT_ANY
/// 哨兵 + 私有表——PI 双保险纪律不因 C-4 破；恒满足项条件化纪律同前——环
/// 空时 endK2-WRITABLE 不入列防 drain 相位钉死）。
extern "C" fn task_console(arg: usize) -> ! {
    use crate::handle::{ERR_AGAIN, ERR_BAD_STATE, ERR_BUSY, ERR_TIMEDOUT, SIGNAL_READABLE, SIGNAL_WRITABLE};
    use crate::syscall::{NR_CHANNEL_RECV, NR_CHANNEL_SEND, NR_CLOCK_READ, NR_OBJECT_WAIT_MANY};
    let h_end_k = arg as u32;
    let h_dummy = (arg >> 32) as u32;
    let h_rx = rx_ev_h();
    let mut h_bsh = bsh_in_h(); // 对端终局后置 0（见下方排水处）
    // GUI-1 段②：fb 上屏端（0 = 非 EFI-GOP 路，fan-out 全跳过；对端终局后置 0，
    // 见下方 send 处）。
    let mut h_fb = fb_pipe_h();
    let mut mirror = linear_console::Mirror::take();
    let key_tx = DESKTOP_KEY_TX.load(core::sync::atomic::Ordering::Acquire);
    let mut usb = usb_console::Keyboard::open(key_tx != 0);
    // wait_many 四数组（栈上、EL1 内核高半——copy_from_user 的 EL1 分支收）。
    let hs = [h_end_k, h_dummy, h_rx, h_bsh];
    let sigs = [SIGNAL_READABLE, 1u64 << 32, RX_EV_BIT, SIGNAL_WRITABLE];
    let mut now: u64 = 0;
    // SAFETY: svc 同步异常；栈变量私有（内核高半，copy 直拷）。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    let (mut idx, mut observed): (u64, u64) = (0, 0);
    let (pidx, pobs) = (
        core::ptr::addr_of_mut!(idx) as u64,
        core::ptr::addr_of_mut!(observed) as u64,
    );
    let mut buf = [0u8; 256];
    // P5 A-1：RX 消费面——搬出缓冲（= 环容量 → 包络内必搬空）、计数。
    let mut rxbuf = [0u8; berry_hal_aarch64::uart::RX_RING_SIZE];
    // C-4：原始行观察窗（token 判定专用——96B 帽钉满即不匹配；可打印
    // ASCII 之外（DEL/ESC/控制字节）不进观察面——编辑语义在 bsh）。
    let mut raw = [0u8; 96];
    let mut rlen = 0usize;
    // C-4r：转发吸收环（128B 字节级 FIFO——逐字节透传的吸收面回归修复，
    // 见任务头注）。fhead=出位、ftail=入位、flen=在环字节数。
    let mut fring = [0u8; 128];
    let (mut fhead, mut ftail, mut flen) = (0usize, 0usize, 0usize);
    let mut fwd_drop: u64 = 0;
    // GUI-1 段②：fb fan-out 丢弃计数（guifbd 未起/慢 = 有界丢弃；RX ok
    // 行尾诊断位，正常 EFI 链稳态应恒 0——矩阵打印节流下 8 深队列+秒级
    // 排水不构成背压面）。
    let mut fb_drop: u64 = 0;
    let mut rx_total: u64 = 0;
    let mut rx_ok_done = false;
    // P1 批量写：drain 突发汇流缓冲——一次 drain 突发 ≤ CHAN_DEPTH(8) ×
    // CHAN_MSG_MAX(256) = 2048B，整突发单锁窗写完（SMP 下生产者边排边灌的
    // 超界段 = 中途冲刷续排，见 drain 循环）。栈 16KB，局部总量 ~2.8KB 安全。
    let mut stage = [0u8; 2048];
    let mut slen = 0usize;
    let (mut n, mut nh): (u64, u64);
    loop {
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "console: clock_read");
        // 第 4 项（endK2 WRITABLE）**只在吸收环非空时入列**——bsh 缺席/无键盘
        // 输入时 endB2 队列恒空 = 该项恒满足 → wait_many 立即返 idx==3 → console
        // 永不入睡：既违 tickless 纪律，更把 drain 相位钉死在 RR 环上（环序固定
        // 后，填槽序末位的自旋生产者结构性饿死——A-2 实踩，svcmgr send_spin
        // 「SVC ok」每片只见满队）。环空 = 3 项真睡（A-1 形态，相位随发送方
        // 唤醒旋转）；环非空 = 4 项入列，idx==3 即排水窗。
        let n_items: u64 = if flen > 0 { 4 } else { 3 };
        let r = svc6(
            NR_OBJECT_WAIT_MANY as u64,
            hs.as_ptr() as u64,
            sigs.as_ptr() as u64,
            n_items,
            // On the polling board, keep a wake deadline through tickless idle.
            now + if berry_hal_aarch64::alt_board() { 20_000_000 } else { 10_000_000_000 },
            pidx,
            pobs,
        );
        assert!(
            r == 0 || r == ERR_TIMEDOUT as i64,
            "console: wait_many 异常 ret={}",
            r
        );
        if r == 0 {
            // 哑 Event（idx==1）永不置位 = 命中它即接线错乱；endK(0)/RX(2)/
            // endK2-WRITABLE(3) 合法（idx==3 = bsh 队列腾位——pending 重发窗）。
            assert!(
                idx == 0 || idx == 2 || idx == 3,
                "console: wait 命中须 endK(0)/RX(2)/endK2(3)，得 {}",
                idx
            );
        }
        // P5 A-1：RX 消费——包络内搬空环 + 清位（不变量闭环）；包络内无
        // SVC/阻塞。**每次唤醒无条件执行**（不只 RX 命中时）：wait 返回与
        // IRQ 置位间的任意交错（早到/迟到/心跳超时顺带）都收敛到「环搬空 +
        // 位清零」，无丢唤醒窗口。
        berry_hal_aarch64::disable_irq();
        let mut nrx = berry_hal_aarch64::uart::rx_pop_all(&mut rxbuf);
        // SAFETY: 包络内与 RX IRQ 生产者串行；RX_EV_REF boot 后不变。
        unsafe { rx_ev_clear() };
        berry_hal_aarch64::enable_irq();
        // USB runs in task context, after the PL011 ring has released its IRQ mask.
        if let Some(kbd) = &mut usb {
            let count = kbd.poll(&mut rxbuf[nrx..], |packet| {
                key_tx != 0 && svc6(NR_CHANNEL_SEND as u64, key_tx as u64,
                    packet.as_ptr() as u64, packet.len() as u64, 0, 0, 0) == 0
            });
            if key_tx == 0 {
                nrx += count;
            } else if count != 0 {
                // Best effort: a missing/slow launcher is not a reason to send
                // desktop input to bsh. Keep each HID batch in one message.
                let _ = svc6(NR_CHANNEL_SEND as u64, key_tx as u64,
                    rxbuf[nrx..].as_ptr() as u64, count as u64, 0, 0, 0);
            }
        }
        for i in 0..nrx {
            let b = rxbuf[i];
            rx_total += 1;
            // C-4 原始行观察（token 判定）：可打印 ASCII 入行、\n/\r 断行
            // 判定 + 清行、控制字节/DEL/ESC 不进（编辑语义在 bsh——观察面
            // 只看可打印序列，smoke `rx\n` 注入与编辑时代等价过）。
            if b == b'\n' || b == b'\r' {
                if !rx_ok_done && rlen == 2 && raw[..2] == *b"rx" {
                    rx_ok_done = true;
                    // 直接 uart（console 即排水者，不走自家通道）；标记条件 =
                    // 收到完整行 token（状态谓词，非注入即达的回声）。整段
                    // PRINT_LOCK 包络（3-1a 判例刀同款——多段 uart_puts 拼行
                    // 被矩阵单字符织入 = smoke「RX ok」前缀假阴性同族面）。
                    berry_hal_aarch64::kern_lock::with_print_lock(|| {
                        berry_hal_aarch64::uart_puts(b"RX ok n=");
                        berry_hal_aarch64::uart_put_dec(rx_total);
                        berry_hal_aarch64::uart_puts(b" lost=");
                        berry_hal_aarch64::uart_put_dec(
                            berry_hal_aarch64::uart::rx_lost() as u64,
                        );
                        // A-2：转发丢弃计数（bsh 断供面诊断位；正常恒 0——
                        // smoke 只 grep "RX ok" 前缀，行尾追加零扰动）。
                        berry_hal_aarch64::uart_puts(b" fdrop=");
                        berry_hal_aarch64::uart_put_dec(fwd_drop);
                        // GUI-1 段②：fb fan-out 丢弃计数（同款行尾诊断位）。
                        berry_hal_aarch64::uart_puts(b" fbdrop=");
                        berry_hal_aarch64::uart_put_dec(fb_drop);
                        berry_hal_aarch64::uart_puts(b"\n");
                    });
                }
                rlen = 0;
            } else if b >= 0x20 && b < 0x7f && rlen < raw.len() {
                raw[rlen] = b;
                rlen += 1;
            }
            // C-4 逐字节透传（无条件——含断行/控制字节：行编辑/echo 归 bsh）
            // = 进转发吸收环；环满丢新计数（顺序保持：老字节先走）。
            if h_bsh == 0 || flen == fring.len() {
                fwd_drop += 1;
            } else {
                fring[ftail] = b;
                ftail = (ftail + 1) % fring.len();
                flen += 1;
            }
        }

        // C-4r：吸收环排水（bsh stdin）——非空即逐字节试发；满 -EBUSY 停排
        // （余量留环，等 idx==3 WRITABLE / 心跳唤醒续排；bsh 缺席/死 = 环满
        // 后丢新，见 fwd_drop）。-EBADSTATE = 对端终局：bsh 退出或崩溃后它的
        // stdin 端随进程销毁——此后键盘输入丢弃并计数、环内残留一并丢，串口输出
        // 照走（与上面 fb 转发同一处置：用户态进程一死不该整机陪葬——此前 bsh
        // 一退，用户再敲任何一个键内核就 panic）。其余错码 = 接线错乱（boot
        // 定值 + SEND right 在手），panic 兜底。
        while flen > 0 {
            let rs = svc6(
                NR_CHANNEL_SEND as u64,
                h_bsh as u64,
                core::ptr::addr_of!(fring[fhead]) as u64,
                1,
                0,
                0,
                0,
            );
            if rs == ERR_BAD_STATE as i64 {
                h_bsh = 0;
                fhead = 0;
                ftail = 0;
                flen = 0;
                break;
            }
            assert!(
                rs == 0 || rs == ERR_BUSY as i64,
                "console: bsh-stdin send ret={}",
                rs
            );
            if rs == ERR_BUSY as i64 {
                break;
            }
            fhead = (fhead + 1) % fring.len();
            flen -= 1;
        }
        // drain：排空本端队列（发送侧重试 + 深度 8 → 批量有界）。
        loop {
            n = 256;
            nh = 0;
            let r2 = svc6(
                NR_CHANNEL_RECV as u64,
                h_end_k as u64,
                buf.as_mut_ptr() as u64,
                core::ptr::addr_of_mut!(n) as u64,
                0,
                core::ptr::addr_of_mut!(nh) as u64,
                0,
            );
            if r2 == ERR_AGAIN as i64 {
                break; // 排空——回外层阻塞等
            }
            assert_eq!(r2, 0, "console: recv 异常");
            if let Some(screen) = &mut mirror { screen.write(&buf[..n as usize]); }
            // GUI-1 段②：fb 上屏 fan-out——整段 best-effort 一发（n ≤ 256B
            // = channel 内联额度内；满 -EBUSY/-EAGAIN → 丢弃 + fb_drop 计数
            // 不重试不阻塞，保串口主路——guifbd 未起（boot 早期）/慢的输出
            // 丢 = 既定语义）。零长 EOF 消息不转发（guifbd 无收口语义，省
            // 队列槽）。
            // -EBADSTATE = 对端终局：收端对象已随持有它的进程销毁（guifbd 退出、
            // 崩溃或被监督重启——旧端随旧进程作废）。这不是接线错乱，是用户态
            // 显示服务的生命周期面：处置 = 显示转发从此关掉（h_fb 置 0，此后零
            // 发送）、这一条计入 fb_drop，串口主路照走。首版在这里 panic 兜底，
            // 等于用户态显示服务一死整机陪葬，连带把它自己的遗言（此刻还在
            // console 队列里的 panic 行）一起吞掉（2026-11-30 开机双模式整合靴
            // 实抓：guifbd 首启即死，串口上只看得到下游 gui-wmd 的自陷）。其余
            // 非满错码 = 接线错乱（boot 定值 + SEND right 在手），panic 兜底。
            if h_fb != 0 && n > 0 {
                let rf = svc6(
                    NR_CHANNEL_SEND as u64,
                    h_fb as u64,
                    buf.as_ptr() as u64,
                    n,
                    0,
                    0,
                    0,
                );
                if rf == ERR_BAD_STATE as i64 {
                    h_fb = 0;
                }
                assert!(
                    rf == 0 || rf == ERR_BUSY as i64 || rf == ERR_AGAIN as i64 || rf == ERR_BAD_STATE as i64,
                    "console: fb send ret={}",
                    rf
                );
                if rf != 0 {
                    fb_drop += 1;
                }
            }
            // P1 批量写：消息字节入 stage，整突发一窗落串口（3-1a 判例刀的
            // 粒度升级——原逐条消息一个 PRINT_LOCK 窗 = 每条一个争用点 +
            // ktest 矩阵单字符直写者的 n 次争用面；批量后整突发原子，矩阵
            // 字符只能落突发前后，标记恒完整（判例刀语义只增不减）。消息
            // 间字节序保持（stage 顺序拼接）。stage 满即中途冲刷（SMP 生产
            // 者边排边灌的界；单核队列深 8 → 整突发恰一窗）。
            if slen + n as usize > stage.len() {
                console_stage_flush(&mut stage, &mut slen);
            }
            stage[slen..slen + n as usize].copy_from_slice(&buf[..n as usize]);
            slen += n as usize;
        }
        // 突发收口：整段 stage 单锁窗写完（recv 非阻塞 → 突发边界即冲刷点，
        // 延迟上限 = 本突发字节数，无跨 wait 滞留）。
        console_stage_flush(&mut stage, &mut slen);
    }
}

/// sim-S1 EL1 转发任务（`docs/sim设备通道与契约设计-v1.1.md` §3 裁决案 C：
/// 内核 drain + EL1 转发 + 纯协议 bin）。链 = UART1 RX（HAL 环）→ 帧通道 →
/// simbattery（解码/验证/打 `SIMBAT ok seq=N`）→ 回执通道 → `uart1_tx` 回写
/// 宿主 client。**task_console 全套镜像**：wait_many [UART1 Event:1<<40,
/// 回执:READABLE, (条件)帧SEND:WRITABLE] 10s 心跳帽 → `disable_irq` 包络内
/// `uart1_rx_pop_all` + 清位（「位 0 ⟺ 环空」不变量包络内闭环；包络内无
/// SVC/阻塞）→ 帧块发（`CHAN_MSG_MAX`=256 ≥ 帧帽 98B——一次 drained burst
/// 恰一条 send；-EBUSY = simbattery 欠账，记 pending 偏移等 WRITABLE——
/// console C-4r 吸收环的块级简化版）→ 回执 drain（-EAGAIN 即空）→ 逐字节
/// `uart1_tx`（自带 TXFF 有界自旋）。opt-out 通道 + 私有表 + WAIT_ANY 哨兵
/// （console 同款三保险：固定优先级常驻、错捐断根、退出 donor 面）。常驻
/// 不退出；spawn arg=0（三 handle 全走静态槽）。
extern "C" fn task_simcon(_arg: usize) -> ! {
    use crate::handle::{ERR_AGAIN, ERR_BUSY, ERR_TIMEDOUT, SIGNAL_READABLE, SIGNAL_WRITABLE};
    use crate::syscall::{NR_CHANNEL_RECV, NR_CHANNEL_SEND, NR_CLOCK_READ, NR_OBJECT_WAIT_MANY};
    let h_ev = uart1_ev_h();
    let h_tx = sim_tx_h();
    let h_ack = sim_ack_h();
    // wait_many 三数组（栈上 EL1 内核高半——copy_from_user 的 EL1 分支收）。
    // 第 3 项（帧 SEND WRITABLE）只在 pending 非空时入列——console endK2 条件
    // 项同纪律（恒满足项钉死 drain 相位 = A-2 自旋饿死面）。
    let hs = [h_ev, h_ack, h_tx];
    let sigs = [UART1_EV_BIT, SIGNAL_READABLE, SIGNAL_WRITABLE];
    let mut now: u64 = 0;
    // SAFETY: svc 同步异常；栈变量私有（内核高半，copy 直拷）。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    let (mut idx, mut observed): (u64, u64) = (0, 0);
    let (pidx, pobs) = (
        core::ptr::addr_of_mut!(idx) as u64,
        core::ptr::addr_of_mut!(observed) as u64,
    );
    // 排水缓冲 = 环容量（包络内必搬空）；pending 缓冲 = 环帽 + 帧帽余量
    //（EBUSY 残余 ≤ 帧帽 + 新排水 ≤ 环帽 → 352 几何不溢；溢 = simbattery
    // 死面，丢新计数、SIMBAT 缺席由 smoke 兜底——不 panic 不 wedge）。
    let mut rxbuf = [0u8; berry_hal_aarch64::uart::RX_RING_SIZE];
    let mut pend = [0u8; 352];
    let (mut pend_off, mut pend_len) = (0usize, 0usize);
    let mut sim_drop: u64 = 0;
    let mut ackbuf = [0u8; 256];
    let (mut n, mut nh): (u64, u64);
    loop {
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "simcon: clock_read");
        let n_items: u64 = if pend_off < pend_len { 3 } else { 2 };
        let r = svc6(
            NR_OBJECT_WAIT_MANY as u64,
            hs.as_ptr() as u64,
            sigs.as_ptr() as u64,
            n_items,
            now + 10 * 1_000_000_000,
            pidx,
            pobs,
        );
        assert!(
            r == 0 || r == ERR_TIMEDOUT as i64,
            "simcon: wait_many 异常 ret={}",
            r
        );
        if r == 0 {
            // 命中面全集：ev(0) 注入数据 / ack(1) 回执到 / tx(2) 队列腾位
            //（仅 pending 非空轮入列）。
            assert!(
                idx == 0 || idx == 1 || idx == 2,
                "simcon: wait 命中须 ev(0)/ack(1)/tx(2)，得 {}",
                idx
            );
        }
        // UART1 消费——**每次唤醒无条件执行**（console 同款：wait 返回与 IRQ
        // 置位任意交错——早到/迟到/心跳顺带——都收敛到「环搬空 + 位清零」）。
        // 包络内无 SVC/阻塞（屏蔽窗内切走 = 违约）。
        berry_hal_aarch64::disable_irq();
        let nrx = berry_hal_aarch64::uart::uart1_rx_pop_all(&mut rxbuf);
        // SAFETY: 包络内与 UART1 RX IRQ 生产者串行；引用不变。
        unsafe { uart1_ev_clear() };
        berry_hal_aarch64::enable_irq();
        // 新排水并 pending（残余 + 新到；满 = 消费者死面丢新计数）。
        for i in 0..nrx {
            if pend_len < pend.len() {
                pend[pend_len] = rxbuf[i];
                pend_len += 1;
            } else {
                sim_drop += 1;
            }
        }
        // 帧块发：chunk ≤ CHAN_MSG_MAX(256)——StreamDecoder 字节流语义对任意
        // 分片边界鲁棒（§5 静默重同步）；-EBUSY 停排留余量（下轮第 3 项
        // WRITABLE 唤醒续发）。其它错码 = 接线错乱（boot 定值 + SEND right
        // 在手），panic 兜底。
        while pend_off < pend_len {
            let chunk = core::cmp::min(pend_len - pend_off, 256);
            let rs = svc6(
                NR_CHANNEL_SEND as u64,
                h_tx as u64,
                core::ptr::addr_of!(pend[pend_off]) as u64,
                chunk as u64,
                0,
                0,
                0,
            );
            if rs == ERR_BUSY as i64 {
                break;
            }
            assert_eq!(rs, 0, "simcon: sim 帧 send ret={}", rs);
            pend_off += chunk;
        }
        if pend_off >= pend_len {
            pend_off = 0;
            pend_len = 0;
        }
        // 回执 drain：排空本端队列（simbattery 逐条回 9B ACK；深度 8 → 批量
        // 有界）→ 逐字节 uart1_tx。UART1 单写者 = simcon，无需 PRINT_LOCK
        //（UART0 多写者争面不存在；ACK 帧定界由宿主 client 解码器负责）。
        loop {
            n = 256;
            nh = 0;
            let r2 = svc6(
                NR_CHANNEL_RECV as u64,
                h_ack as u64,
                ackbuf.as_mut_ptr() as u64,
                core::ptr::addr_of_mut!(n) as u64,
                0,
                core::ptr::addr_of_mut!(nh) as u64,
                0,
            );
            if r2 == ERR_AGAIN as i64 {
                break; // 排空——回外层阻塞等
            }
            assert_eq!(r2, 0, "simcon: ack recv 异常 ret={}", r2);
            for i in 0..n as usize {
                berry_hal_aarch64::uart::uart1_tx(ackbuf[i]);
            }
        }
        // 诊断面：心跳顺带打丢弃计数（健康路径恒 0 且无行——只在丢过才打，
        // 零扰动 smoke 面；TXFF 触界同 UART1_TX_LOST 静默计数面）。
        if sim_drop > 0 {
            berry_hal_aarch64::kern_lock::with_print_lock(|| {
                berry_hal_aarch64::uart_puts(b"SIM drop=");
                berry_hal_aarch64::uart_put_dec(sim_drop);
                berry_hal_aarch64::uart_puts(b"\n");
            });
        }
    }
}

// ---- 4-3c intent 验收六任务（全真 SVC；ADR #42 五件套，`berry_sched::intent`）----

/// 4-3c handle 传递槽（spawn 只有单 usize 参——多 handle 走静态槽传递）。
/// boot 在 spawn 前写入、先于一切任务读（单核 IRQ 屏蔽窗 = 无竞态）；槽位
/// 表见 main 的 4-3c 段注释。
static mut INTENT_H: [u32; 12] = [0; 12];

/// INTENT 开机验收链收尾旗标（回收排水刀）：[`task_intent_probe`] 走完断言、放行
/// E_rel 之后置真，此后只读。用途 = 门控探针让路——REAPLB 与 REAPSMP 的驱动任务
/// 在起忙任务（或进要在 CPU0 上空转的那一幕）之前等它（[`wait_intent_chain`]）：
/// 两枚探针的忙任务与驱动任务优先级 9、10，会把全体优先级不高于 8 的任务压住，开机
/// 即起就压住这条验收链本身——链要等探针窗（约 7.4 秒）过了才续跑，it_probe 等满
/// 8 片或 400 毫秒时 sinkB 还没走到入睡（实测四靴一靴：`E INTENT probe saw
/// mid/a/b/slow=1/1/0/1`）。等旗标是状态判据，不是赌时长。原子 static（非
/// static mut），不入册 writable_globals。
static INTENT_CHAIN_DONE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// 读 4-3c 传递槽（任务侧）。
fn it_h(i: usize) -> u32 {
    // SAFETY: 只读；全部写点先于任务启动（boot 顺序）。
    unsafe { *core::ptr::addr_of!(INTENT_H).cast::<u32>().add(i) }
}

/// it_driver（declared INTERACTIVE 0x02，首手）：三发——CH1 借出 0x02 给
/// mid、CH3 opt-out 通道照发（拒借在收方结算侧）、CH5 借出 0x02 给 slow。
/// driver 先入队（spawn FIFO）→ 收方 recv 必不空。发完即退。
extern "C" fn task_intent_driver(_arg: usize) -> ! {
    use crate::syscall::NR_CHANNEL_SEND;
    let msg = *b"ITK!\0\0\0\0";
    for &slot in &[0usize, 4, 9] {
        assert_eq!(
            svc6(NR_CHANNEL_SEND as u64, it_h(slot) as u64,
                 msg.as_ptr() as u64, 8, 0, 0, 0),
            0,
            "it_driver: send 槽 {} 须成功（driver 先于收方入队）", slot
        );
    }
    berry_sched::exit_current()
}

/// it_mid（declared BACKGROUND 0x04）：recv CH1 借入 0x02（hop=0 结算）→
/// send CH2 借入转发（快照 hop+1/acc+持有段——sinkA 的 hop==1 即本跳活证）→
/// recv CH3（opt-out 通道：不结算，回落 declared 0x04，含清掉他途借入）。
/// 此后纯睡不醒（deadline=MAX），留 SLEEPQ 供 probe 断言。
extern "C" fn task_intent_mid(_arg: usize) -> ! {
    use crate::syscall::{NR_CHANNEL_RECV, NR_CHANNEL_SEND};
    let mut buf = [0u8; 8];
    let (mut n, mut nh): (u64, u64) = (8, 0);
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, it_h(1) as u64, buf.as_mut_ptr() as u64,
             core::ptr::addr_of_mut!(n) as u64, 0,
             core::ptr::addr_of_mut!(nh) as u64, 0),
        0,
        "it_mid: recv CH1（借入 0x02）"
    );
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, it_h(2) as u64, buf.as_ptr() as u64, 8, 0, 0, 0),
        0,
        "it_mid: 转发 CH2（借入快照 hop+1）"
    );
    n = 8; // 容量 in-out 每次 recv 前重置
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, it_h(5) as u64, buf.as_mut_ptr() as u64,
             core::ptr::addr_of_mut!(n) as u64, 0,
             core::ptr::addr_of_mut!(nh) as u64, 0),
        0,
        "it_mid: recv CH3（opt-out 拒借回落）"
    );
    // 契约包络（复盘雷 2 残留诊断）：block_current 须 IRQ 屏蔽窗内调用（SVC
    // 语境天然满足；内核任务显式 disable——sched.rs 契约）。裸调时入 SLEEPQ→
    // 摘环→置 Blocked→切走 各步间可被 tick 闯入（身份错乱/Blocked 覆写等窗口）。
    // 本睡 MAX 帽永不醒（obj=0 唤不醒），无续行侧 enable 面。S-2 E0 起包络
    // 升级 klock_enter（F32，草案 §2.3）：睡前放锁由 block_current 舞蹈自动
    //（Task 位分诊），进锁窗只为 enqueue——本睡永不归，klock_exit 不可达。
    berry_hal_aarch64::kern_lock::klock_enter();
    berry_sched::block_current(0, 0, u64::MAX); // 纯睡永不醒：留 SLEEPQ 供 probe 断言
    unreachable!("it_mid: u64::MAX 不到期")
}

/// it_sinkA（declared UTILITY 0x03）：recv CH2——mid 借入转发的消息
///（intent 0x02 / hop 1 / acc>0）结算借入生效。此后纯睡，字段定格供 probe
/// 断言（eff==0x02、hop==1）。
extern "C" fn task_intent_sink_a(_arg: usize) -> ! {
    use crate::syscall::NR_CHANNEL_RECV;
    let mut buf = [0u8; 8];
    let (mut n, mut nh): (u64, u64) = (8, 0);
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, it_h(3) as u64, buf.as_mut_ptr() as u64,
             core::ptr::addr_of_mut!(n) as u64, 0,
             core::ptr::addr_of_mut!(nh) as u64, 0),
        0,
        "it_sinkA: recv CH2（两跳链尾）"
    );
    // 契约包络同 it_mid（block_current 屏蔽窗纪律；本睡永不醒；klock_enter
    // 同款——睡眠放锁由舞蹈自动）。
    berry_hal_aarch64::kern_lock::klock_enter();
    berry_sched::block_current(0, 0, u64::MAX);
    unreachable!("it_sinkA: u64::MAX 不到期")
}

/// it_sinkB（declared UTILITY 0x03）：三连收——CH4a 伪造 hop 帽（拒传播回
/// 落）→ wait_one(CH6, READABLE) 阻塞等 slow 睡 200ms 后发出（4-2 阻塞链
/// 复用，不赌时序）→ recv CH6（slow 的降级转发件，Own 不计数）→ recv CH4b
/// 伪造链累计封顶（拒传播回落）。终态 eff==declared 0x03。
extern "C" fn task_intent_sink_b(_arg: usize) -> ! {
    use crate::handle::SIGNAL_READABLE;
    use crate::syscall::{NR_CHANNEL_RECV, NR_CLOCK_READ, NR_OBJECT_WAIT_ONE};
    let mut buf = [0u8; 8];
    let (mut n, mut nh): (u64, u64) = (8, 0);
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, it_h(6) as u64, buf.as_mut_ptr() as u64,
             core::ptr::addr_of_mut!(n) as u64, 0,
             core::ptr::addr_of_mut!(nh) as u64, 0),
        0,
        "it_sinkB: recv CH4a（hop 帽拒传播）"
    );
    let mut now: u64 = 0;
    // SAFETY: 本任务内核栈局部变量，活过调用。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "it_sinkB: clock_read");
    let mut observed = 0u64;
    // SAFETY: 同上。
    let pobs = core::ptr::addr_of_mut!(observed) as u64;
    assert_eq!(
        svc6(NR_OBJECT_WAIT_ONE as u64, it_h(7) as u64, SIGNAL_READABLE,
             now + 100 * 1_000_000_000, pobs, 0, 0),
        0,
        "it_sinkB: wait CH6 READABLE（slow 发出唤醒）"
    );
    assert!(observed & SIGNAL_READABLE != 0, "it_sinkB: observed 须含 READABLE");
    n = 8;
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, it_h(7) as u64, buf.as_mut_ptr() as u64,
             core::ptr::addr_of_mut!(n) as u64, 0,
             core::ptr::addr_of_mut!(nh) as u64, 0),
        0,
        "it_sinkB: recv CH6（降级转发件）"
    );
    n = 8;
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, it_h(8) as u64, buf.as_mut_ptr() as u64,
             core::ptr::addr_of_mut!(n) as u64, 0,
             core::ptr::addr_of_mut!(nh) as u64, 0),
        0,
        "it_sinkB: recv CH4b（链累计封顶拒传播）"
    );
    // 契约包络同 it_mid（block_current 屏蔽窗纪律；本睡永不醒；klock_enter
    // 同款——睡眠放锁由舞蹈自动）。
    berry_hal_aarch64::kern_lock::klock_enter();
    berry_sched::block_current(0, 0, u64::MAX);
    unreachable!("it_sinkB: u64::MAX 不到期")
}

/// it_slow（declared BACKGROUND 0x04）：recv CH5 借入 0x02 → 睡 200ms（超
/// 每跳预算 50ms）→ send CH6：快照降级——借来的 0x02 不再传播，装自己的
/// declared 0x04（budget_capped 计数 + trace 行）。**借入字段保持**（无回
/// 落事件——转发降级不清自身借入，probe 断言 eff==0x02）。
extern "C" fn task_intent_slow(_arg: usize) -> ! {
    use crate::syscall::{NR_CHANNEL_RECV, NR_CHANNEL_SEND, NR_CLOCK_READ, NR_THREAD_SLEEP};
    let mut buf = [0u8; 8];
    let (mut n, mut nh): (u64, u64) = (8, 0);
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, it_h(10) as u64, buf.as_mut_ptr() as u64,
             core::ptr::addr_of_mut!(n) as u64, 0,
             core::ptr::addr_of_mut!(nh) as u64, 0),
        0,
        "it_slow: recv CH5（借入 0x02）"
    );
    let mut now: u64 = 0;
    // SAFETY: 本任务内核栈局部变量，活过调用。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "it_slow: clock_read");
    assert_eq!(
        svc4(NR_THREAD_SLEEP as u64, now + 200_000_000, 0, 0),
        0,
        "it_slow: 睡 200ms（超每跳预算 50ms）"
    );
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, it_h(11) as u64, buf.as_ptr() as u64, 8, 0, 0, 0),
        0,
        "it_slow: send CH6（降级转发）"
    );
    // 契约包络同 it_mid（block_current 屏蔽窗纪律；本睡永不醒；klock_enter
    // 同款——睡眠放锁由舞蹈自动）。
    berry_hal_aarch64::kern_lock::klock_enter();
    berry_sched::block_current(0, 0, u64::MAX);
    unreachable!("it_slow: u64::MAX 不到期")
}

/// it_probe（验收司机）：睡 max(8 slice, 400ms) 墙钟（slice_ns 换算同
/// waker2——clock 域确定性；400ms 墙钟下限 = 2× it_slow 200ms 被测事件
///——高 slice_hz 档 8×slice 缩到 32/8ms 司机早醒断言炸，46 号案 a 修窗）
/// 等全链落定 → 遍历 SLEEPQ 断言四睡眠者 intent 字段 + 遥测三计数
/// 器（borrows≥3 / hop_capped≥1 / budget_capped≥2——send 降级 + recv 封顶
/// 两路）→ 打 `INTENT ok`（smoke 第 19 标记）→ exit。字段即机器关卡：借入
/// 生效 / opt-out 回落 / hop==1 转发活证 / 双帽拒传播 / 降级转发不清借入，
/// 全链一次断言。
extern "C" fn task_intent_probe(_arg: usize) -> ! {
    use crate::syscall::{NR_CLOCK_READ, NR_THREAD_SLEEP};
    let freq = berry_hal_aarch64::timer::cntfrq();
    let slice_ns = berry_hal_aarch64::timer::slice_cycles() * 1_000_000_000 / freq;
    let mut now: u64 = 0;
    // SAFETY: 本任务内核栈局部变量，活过调用。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "it_probe: clock_read");
    // 46 号案 a：等待窗加墙钟下限——10Hz 恒等（8×100ms=800ms 取大端，
    // 谱系零回归）；250/1000Hz 档 8×slice 仅 32/8ms < it_slow 200ms 被
    // 测事件，司机早醒断言炸（P0 跨线冲突）。400ms=2× 被测事件兜底；
    // 魔数对：it_slow 200ms 睡改则此处跟改。
    assert_eq!(
        svc4(NR_THREAD_SLEEP as u64,
             now + core::cmp::max(8 * slice_ns, 400_000_000), 0, 0),
        0,
        "it_probe: thread_sleep ≥8 slice 且 ≥400ms 墙钟（等全链落定）"
    );
    // 较多 vCPU 的 TCG 宿主可能在这个时限内只执行到 CH6 等待。四枚任务最终
    // 都以纯睡 + 无限截止停驻；只接受这个确定的状态，不用中间态猜测链已完成。
    let stop = now.saturating_add(5_000_000_000);
    loop {
        let mut ready = 0u8;
        let mut blocked = 0u8;
        let mut slow_deadline = 0u64;
        let flags = berry_hal_aarch64::irq_save();
        berry_hal_aarch64::disable_irq();
        let sq = berry_sched::sq_lock();
        berry_sched::for_each_sleeper(|t| {
            let bit = match t.name {
                b"it_mid" => 1, b"it_sinkA" => 2, b"it_sinkB" => 4, b"it_slow" => 8, _ => 0,
            };
            blocked |= bit;
            if bit == 8 { slow_deadline = t.wait_deadline; }
            if t.wait_obj == 0 && t.wait_deadline == u64::MAX { ready |= bit; }
        });
        berry_sched::sq_unlock(sq);
        berry_hal_aarch64::irq_restore(flags);
        if ready == 15 { break; }
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0);
        if now >= stop {
            // 只在失败时采样本核环，遵循 SQ → RQ 次序，不把观察者变成定时热路径。
            let mut local = 0u8;
            let flags = berry_hal_aarch64::irq_save();
            berry_hal_aarch64::disable_irq();
            let sq = berry_sched::sq_lock();
            let rq = berry_sched::pi_rq_lock();
            berry_sched::for_each_runnable(|t| {
                local |= match t.name {
                    b"it_mid" => 1, b"it_sinkA" => 2, b"it_sinkB" => 4, b"it_slow" => 8, _ => 0,
                };
            });
            berry_sched::pi_rq_unlock(rq);
            berry_sched::sq_unlock(sq);
            berry_hal_aarch64::irq_restore(flags);
            panic!("it_probe: final sleep timeout mask={ready:#x} blocked={blocked:#x} local={local:#x} slow_vct={slow_deadline} now_ns={now} stop_ns={stop}");
        }
        assert_eq!(svc4(NR_THREAD_SLEEP as u64, now.saturating_add(slice_ns).min(stop), 0, 0), 0);
    }
    let (mut saw_mid, mut saw_a, mut saw_b, mut saw_slow) = (false, false, false, false);
    // 超时扫描持 SQ 而非 KL。复核最终字段也必须持同一把结构锁。
    let flags = berry_hal_aarch64::irq_save();
    berry_hal_aarch64::disable_irq();
    let sq = berry_sched::sq_lock();
    berry_sched::for_each_sleeper(|t| {
        match t.name {
            b"it_mid" => {
                saw_mid = true;
                assert_eq!(t.intent_effective, berry_sched::INTENT_BACKGROUND,
                           "it_probe: mid 须 opt-out 回落 0x04");
            }
            b"it_sinkA" => {
                saw_a = true;
                assert_eq!(t.intent_effective, berry_sched::INTENT_INTERACTIVE,
                           "it_probe: sinkA 须借入 0x02");
                assert_eq!(t.intent_hop, 1,
                           "it_probe: sinkA hop==1（mid 借入转发活证）");
            }
            b"it_sinkB" => {
                saw_b = true;
                assert_eq!(t.intent_effective, berry_sched::INTENT_UTILITY,
                           "it_probe: sinkB 须双帽+降级后回落 0x03");
            }
            b"it_slow" => {
                saw_slow = true;
                assert_eq!(t.intent_effective, berry_sched::INTENT_INTERACTIVE,
                           "it_probe: slow 借入须保持（转发降级不清借入）");
            }
            _ => {}
        }
    });
    berry_sched::sq_unlock(sq);
    berry_hal_aarch64::irq_restore(flags);
    // 44 号 §4-14 顺手刀：断言前打独立诊断行——panic 消息不含「缺哪个睡眠者」，
    // 且 BCTS/smoke 日志面只 grep 标记行（INTENT 缺席不报因）；诊断行直给四
    // 睡眠者在席位（1/0 × mid/a/b/slow），日志即证据、无需读源解码。
    if !(saw_mid && saw_a && saw_b && saw_slow) {
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"E INTENT probe saw mid/a/b/slow=");
            berry_hal_aarch64::uart_put_dec(saw_mid as u64);
            berry_hal_aarch64::uart_puts(b"/");
            berry_hal_aarch64::uart_put_dec(saw_a as u64);
            berry_hal_aarch64::uart_puts(b"/");
            berry_hal_aarch64::uart_put_dec(saw_b as u64);
            berry_hal_aarch64::uart_puts(b"/");
            berry_hal_aarch64::uart_put_dec(saw_slow as u64);
            berry_hal_aarch64::uart_puts(b"\n");
        });
    }
    assert!(saw_mid && saw_a && saw_b && saw_slow,
           "it_probe: sleepers mid/a/b/slow not all online");
    assert!(crate::telemetry::intent_borrows() >= 3,
           "it_probe: 借入计数须 ≥3（mid/sinkA/slow 三次结算）");
    assert!(crate::telemetry::intent_hop_capped_total() >= 1,
           "it_probe: hop 帽计数须 ≥1（CH4a）");
    assert!(crate::telemetry::intent_budget_capped_total() >= 2,
           "it_probe: 时间帽计数须 ≥2（slow send 降级 + CH4b 结算封顶）");
    // S-4 4-2：双核窗标记行 PRINT_LOCK 收编（同 K BLOCK——裸打撕行面）。
    // 开机双模式 §9：按 PROD_FORM 门控到 ktest 形（生产形零新增串口行）。
    if !prod_form() {
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"I INTENT ok\n");
        });
    }
    berry_sched::exit_current()
}

// ---- 4-4 fastpath/slowpath 验收 bench（表见 main 的 4-4 段注释）----

/// bench 轮数：128 轮 × 每轮 µs–ms 级 = 整体 ms 级完成（prio 16/32 独占，
/// 先于一切矩阵/intent 任务跑完退出）。
const FAST_ROUNDS: u64 = 128;

/// fa_pong（prio 32，持 B 端）：每轮 wait READABLE 阻塞（正常路径被 ping 的
/// send fastpath 定点唤醒 + 直切上 CPU）→ recv 验 PING → 回 PONG（此刻 ping
/// 尚 Ready 未睡 → 这条 send 恒走 slowpath，bench 的 miss 来源）。N 轮后
/// exit——末轮回件后即退，不在 SLEEPQ 留尾。
extern "C" fn task_fast_ponger(arg: usize) -> ! {
    use crate::handle::SIGNAL_READABLE;
    use crate::syscall::{NR_CHANNEL_RECV, NR_CHANNEL_SEND, NR_CLOCK_READ, NR_OBJECT_WAIT_ONE};
    let hb = arg as u32;
    let mut buf = [0u8; 8];
    for _ in 0..FAST_ROUNDS {
        let mut now: u64 = 0;
        // SAFETY: 本任务内核栈局部变量，活过调用。
        let pnow = core::ptr::addr_of_mut!(now) as u64;
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "fa_pong: clock_read");
        let mut observed = 0u64;
        // SAFETY: 同上。
        let pobs = core::ptr::addr_of_mut!(observed) as u64;
        // 10s 帽兜底：断链（fastpath 漏醒）则到点 -ETIMEDOUT 断言失败 = smoke
        // FAIL（fail loud，不静默挂死拖 DEADLINE_BOOT）。
        assert_eq!(
            svc6(NR_OBJECT_WAIT_ONE as u64, hb as u64, SIGNAL_READABLE,
                 now + 10_000_000_000, pobs, 0, 0),
            0,
            "fa_pong: wait READABLE（ping send 定点唤醒）"
        );
        assert!(observed & SIGNAL_READABLE != 0, "fa_pong: observed 须含 READABLE");
        let (mut n, mut nh): (u64, u64) = (8, 0); // 容量 in-out（recv 前备好）
        assert_eq!(
            svc6(NR_CHANNEL_RECV as u64, hb as u64, buf.as_mut_ptr() as u64,
                 core::ptr::addr_of_mut!(n) as u64, 0,
                 core::ptr::addr_of_mut!(nh) as u64, 0),
            0,
            "fa_pong: recv PING"
        );
        assert!(buf[..4] == *b"PING", "fa_pong: 载荷须 PING");
        buf[..4].copy_from_slice(b"PONG"); // 回件换文（PING→PONG）
        assert_eq!(
            svc6(NR_CHANNEL_SEND as u64, hb as u64, buf.as_ptr() as u64, 4, 0, 0, 0),
            0,
            "fa_pong: 回 PONG"
        );
    }
    berry_sched::exit_current()
}

/// fa_ping（prio 16，持 A 端）：每轮计 t0 → send PING（fastpath 检查链全过 →
/// 直切到 pong）→ 被切回（pong 回件后 block）→ wait poll 即命中 PONG 在队
///（deadline=0 纯 poll——断链 -EAGAIN 秒失败）→ recv 验回显 → 累计 RT。收尾
/// 断言三计数器（hits/miss/direct，弹性 N-2 容 tick 边角）+ 打 `FAST ok`
///（smoke 第 20 标记）与 RT 数字（ticks 均值 + 1GHz 参考 cycle = ticks×1e9/
/// CNTFRQ——TCG 先出量级，真机复测标注）。
extern "C" fn task_fast_pinger(arg: usize) -> ! {
    use crate::handle::SIGNAL_READABLE;
    use crate::syscall::{NR_CHANNEL_RECV, NR_CHANNEL_SEND, NR_OBJECT_WAIT_ONE};
    let ha = arg as u32;
    let freq = berry_hal_aarch64::timer::cntfrq();
    let mut buf = [0u8; 8];
    let mut rt_ticks: u64 = 0;
    for _ in 0..FAST_ROUNDS {
        buf[..4].copy_from_slice(b"PING");
        let t0 = berry_hal_aarch64::timer::cntvct();
        assert_eq!(
            svc6(NR_CHANNEL_SEND as u64, ha as u64, buf.as_ptr() as u64, 4, 0, 0, 0),
            0,
            "fa_ping: send PING（fastpath：pong 在睡等 READABLE）"
        );
        let mut observed = 0u64;
        // SAFETY: 本任务内核栈局部变量，活过调用。
        let pobs = core::ptr::addr_of_mut!(observed) as u64;
        // poll-first 命中：pong 回件先于切回 ping 落队（确定性时序），零阻塞。
        assert_eq!(
            svc6(NR_OBJECT_WAIT_ONE as u64, ha as u64, SIGNAL_READABLE, 0, pobs, 0, 0),
            0,
            "fa_ping: wait poll 命中（PONG 已在队；断链 -EAGAIN 即 FAIL）"
        );
        let (mut n, mut nh): (u64, u64) = (8, 0); // 容量 in-out（recv 前备好）
        assert_eq!(
            svc6(NR_CHANNEL_RECV as u64, ha as u64, buf.as_mut_ptr() as u64,
                 core::ptr::addr_of_mut!(n) as u64, 0,
                 core::ptr::addr_of_mut!(nh) as u64, 0),
            0,
            "fa_ping: recv PONG"
        );
        assert!(buf[..4] == *b"PONG", "fa_ping: 载荷须 PONG");
        rt_ticks += berry_hal_aarch64::timer::cntvct() - t0;
    }
    let (hits, miss, direct) = (
        crate::telemetry::ipc_fast_hits(),
        crate::telemetry::ipc_fast_misses(),
        crate::telemetry::ipc_direct_total(),
    );
    assert!(hits >= FAST_ROUNDS - 2,
            "fa_ping: fastpath 命中须 ≥N-2（实跑 {}）", hits);
    assert!(miss >= 1, "fa_ping: slowpath 须有走数（pong 回件时 ping Ready 未睡）");
    assert!(direct >= FAST_ROUNDS - 2,
            "fa_ping: 直切须 ≥N-2（32>16 每轮必切；实跑 {}）", direct);
    // g3-1d 检查点观测面：ckpt= 为**全局累计**命中数（SVC 派发尾落点主导，
    // 段出口只占少数）——真判别力 = 全局绊网：PreemptSpan 泄漏钉死 count>0
    // ⇒ 全站空探（计数>0 直返）⇒ 此处归零即断（f4 g3-1d p1 语义正名：对
    // 「段出口是否真探」零判别——逐段判别需每轮基线相对增量 ≥2×128）。
    // 行尾字段不新增金丝雀行族（f4 g3-1d 预警②零同步负担）。
    let ckpt = berry_sched::preempt_checkpoint_hits();
    assert!(ckpt >= 1, "fa_ping: 检查点全局计数归零——疑 PreemptSpan 泄漏使全站空探（实跑 {}）", ckpt);
    let avg_ticks = rt_ticks / FAST_ROUNDS;
    let ref_cyc = avg_ticks * 1_000_000_000 / freq; // 1GHz 参考 cycle（数值 = ns）
    // S-4 4-2：双核窗标记行 PRINT_LOCK 收编（多段拼行整段入锁——RX ok 同款）。
    // 开机双模式 §9：按 PROD_FORM 门控到 ktest 形（生产形零新增串口行；bench
    // 轮照跑、断言照旧）。
    if !prod_form() {
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"F FAST ok\n  rt_ticks=");
        berry_hal_aarch64::uart_put_dec(avg_ticks);
        berry_hal_aarch64::uart_puts(b" ref_cyc=");
        berry_hal_aarch64::uart_put_dec(ref_cyc);
        berry_hal_aarch64::uart_puts(b" hits=");
        berry_hal_aarch64::uart_put_dec(hits);
        berry_hal_aarch64::uart_puts(b" miss=");
        berry_hal_aarch64::uart_put_dec(miss);
        berry_hal_aarch64::uart_puts(b" direct=");
        berry_hal_aarch64::uart_put_dec(direct);
        berry_hal_aarch64::uart_puts(b" ckpt=");
        berry_hal_aarch64::uart_put_dec(ckpt);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    }
    berry_sched::exit_current()
}

/// svc_tag（4-5 前置自证，prio 0）：私有表 tag 任务——两断言判别
/// `caller_table` 的 EL1 tag 路由：① 自己表 handle poll 空队列 → -EAGAIN
/// （表内有效；-EBADF 即误路由共享表）；② 共享表真 handle（fa B 端）→
/// -EBADF（自己表查无；-EAGAIN 即还在走共享表）。poll-only 不睡，验完即
/// exit（断言炸 = KERNEL PANIC → 后续标记缺失 = smoke FAIL，fail loud）。
extern "C" fn task_svc_tag(arg: usize) -> ! {
    use crate::handle::SIGNAL_READABLE;
    use crate::syscall::NR_OBJECT_WAIT_ONE;
    let h_own = arg as u32;
    let h_shared = (arg >> 32) as u32;
    let mut observed = 0u64;
    // SAFETY: 本任务内核栈局部变量，活过调用。
    let pobs = core::ptr::addr_of_mut!(observed) as u64;
    assert_eq!(
        svc6(NR_OBJECT_WAIT_ONE as u64, h_own as u64, SIGNAL_READABLE, 0, pobs, 0, 0),
        -11, // -EAGAIN：自己表 handle 有效、队列空（误路由共享表则 -EBADF=-9）
        "svc_tag: 自己表 handle poll 空队列须 -EAGAIN"
    );
    assert_eq!(
        svc6(NR_OBJECT_WAIT_ONE as u64, h_shared as u64, SIGNAL_READABLE, 0, pobs, 0, 0),
        -9, // -EBADF：共享表 handle 在自己表查无（返 -EAGAIN 即还在走共享表）
        "svc_tag: 共享表 handle 须 -EBADF（tag 路由活证）"
    );
    // S-4 4-2：双核窗标记行 PRINT_LOCK 收编（同 K BLOCK——裸打撕行面）。
    // 开机双模式 §9：按 PROD_FORM 门控到 ktest 形（生产形零新增串口行）。
    if !prod_form() {
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"TAGTAB ok\n");
        });
    }
    berry_sched::exit_current()
}

// ---- 4-6 B 半：AI 最小演示（boot spawn 块见 main 尾段；设计 =
// `docs/4-6出口演示设计草案-v1.0.md` B 半管线：遥测 → advisor → 注入 → 执法活证）----

// ---- 用户半信号位登记表（单一事实源——挑新位前必查；新增必登记）----
// 高 32 位用户位（SIGNAL_USER_MASK）的占用登记。此前唯一「登记」是散布各处
// 的散文注释（含「1<<36 全库未用」这类只反映写注释当天的口头声明），多会话
// 并行下已发生真实冲突——a27eb9c 为 waiter 修复新占 1<<38 时 HEAD 无从得知。
// asm 模板魔数无法引用本表，表的价值 = 人查的集中清单 + 编译期去重断言；
// 同一对象上的同位双用途 = 互相清位/误唤醒（waiter 雷的同型成因），显形即 missed
// wakeup 级排障成本；跨对象同位按对象隔离，口径见下方 `1 << 40` 行。ktest 瞬态位
//（sched::init 前跑、运行期不在场）不登记。
const USER_SIGNAL_BITS: &[(u64, &str)] = &[
    (1 << 32, "哑 Event 对照项（console/ponger wait_many，永不 signal）"),
    (1 << 33, "SLEEP_OBJ（4-0 sleeper 条件唤醒）"),
    (1 << 34, "AI_EV_DONE（4-6B bench 完成事件）"),
    (1 << 35, "waiter U3（4-1 路③ 长睡握手）"),
    (1 << 36, "AI_EV_REL（4-6B probe 放行事件）"),
    (1 << 37, "waiter U2（4-1 路② poll 命中）"),
    (1 << 38, "waiter U4（a27eb9c 握手位拆分——合入即生效）"),
    (1 << 39, "RX Event（P5 A-1 console 输入——内核 RX 中断到数据置位）"),
    (1 << 40, "三对象同位，按对象隔离（唤醒谓词键门 = 对象指针相等：同位异对象互不清位，wait_one 互不唤醒；wait_many 哨兵等待者按请求位并集命中任意对象的同位置位，醒后重验归调用方）：① rt_probe 哑 Event（R-1 cyclictest oversleep——永不置位，仅超时醒；RT_EV_BIT）② UART1 RX Event（sim-S1；UART1_EV_BIT——uart1_notify 置位、uart1_ev_clear 清位、task_simcon 等待）③ AM-2b 压力 Event partial 跨阈位（AM2B_PARTIAL_BIT——pressure_partial_cross 置位，裁决③；语义注记另见 tools/abi.toml [[signal]] 注记区，位值登记以本表为准）"),
    (1 << 41, "两占用者同位，按对象隔离（口径同 1 << 40 行）：① soakmon 哑 Event（S-1 soak 心跳——永不置位，仅超时醒；SOAK_EV_BIT）② AM-2b 压力 Event complete 跨阈位（预留，登记不置位——不落常量、无置位点，裁决②；语义注记另见 tools/abi.toml [[signal]] 注记区，位值登记以本表为准）"),
    (1 << 42, "par_probe 哑 Event（S-2b 副核参与金丝雀——永不置位，仅超时醒）"),
    (1 << 43, "tlbs 哑 Event（S-4 4-4 canary 压测 master——永不置位，仅超时醒）"),
    (1 << 44, "alloc 哑 Event（S-5b 相 6 churn 压测 master——永不置位，仅超时醒）"),
    (1 << 45, "ht 哑 Event（S-5b 相 7 风暴压测 master——永不置位，仅超时醒）"),
    (1 << 46, "pp 哑 Event（S-5c 相 8 ping-pong 压测 master——永不置位，仅超时醒）"),
    (1 << 47, "soakload 哑 Event（S-5d 双核 soak 满载载荷 master——永不置位，仅超时醒）"),
    (1 << 48, "lat 握手 Event（G3-4 bench-lat IPC 路——waker wake_matching 唤醒，sleeper 测 wake→run 段）"),
    (1 << 49, "latsgi 位签名（G3-4b bench-lat SGI 路——EL0 sleeper wait_one 位签名门 + 内核 waker Event 置位跨核唤醒）"),
    (1 << 50, "lat 触发 Event 内部位（G3-5 候选① C 形常驻再触发——soakmon 拍后 signal+wake_matching；Event 落内核私有表不经 ABI object_signal 面，登记 = 防撞/去重面〔f4 F8 补〕）"),
    (1 << 51, "dpg 握手位（G4-1 demand 闭环——裸键族共用一位：内核 fault/pager/done 三键 + EL0 键化族 EFAULT×32〔X-5 扩池 8→32〕/EOVERFLOW/EPAGER〔G4-2 起、B-1 池化〕共 37 键；不经 Event 对象，登记 = 防撞/去重面）"),
    (1 << 52, "loadgen 哑 Event（CP-06 A/B 负载生成器——master/sleeper 轮询块与周期睡，永不置位，仅超时醒）"),
    (1 << 53, "sbench 裸键族（04 号审计基线缺口 switch_pair——调度器纪元 A/B 门控 block/wake 往返对叫醒位；不经 Event 对象，登记 = 防撞/去重面）"),
    (1 << 54, "piwh 裸键（4-3b 零命中唤醒验收——W 帮手睡不透明键 K1 所等的位；司机定向唤醒）"),
    (1 << 55, "piwh 哨兵位（同上——WAIT_ANY 哨兵帮手所等的位；司机带此位唤醒把它摘走）"),
    (1 << 56, "ptchurn 哑 Event（多核相 10 页表翻搅压测 master——永不置位，仅超时醒；常量 `PTCHURN_EV_BIT` 在 ktest.rs）"),
];
// 编译期执法：登记表不得重复位（挑位前查表 + 本断言 = 双保险）。
const _: () = {
    let bits = USER_SIGNAL_BITS;
    let mut i = 0;
    while i < bits.len() {
        let mut j = i + 1;
        while j < bits.len() {
            assert!(bits[i].0 != bits[j].0, "user signal bit collision");
            j += 1;
        }
        i += 1;
    }
};
// 编译期钉：表外的同值常量须在表里各有归属——`1 << 40` 行的三个占用者常量（UART1_EV_BIT、
// RT_EV_BIT、AM2B_PARTIAL_BIT）与 `1 << 41` 行的 SOAK_EV_BIT，各自须等于表里某一行的位值
//（任一常量挪位即编译红，提示同步改表行说明；去重断言只比表内行，盖不到表外的常量）。
// 位值仍只在表里写一遍。`1 << 41` 的 complete 预留位不落常量，无钉可加。
const _: () = {
    let bits = USER_SIGNAL_BITS;
    let named = [UART1_EV_BIT, RT_EV_BIT, AM2B_PARTIAL_BIT, SOAK_EV_BIT];
    let mut k = 0;
    while k < named.len() {
        let mut i = 0;
        while i < bits.len() && bits[i].0 != named[k] {
            i += 1;
        }
        assert!(i < bits.len(), "user signal bit constant missing from USER_SIGNAL_BITS");
        k += 1;
    }
};

/// bench 完成事件 E_done 的用户位（占用登记见 [`USER_SIGNAL_BITS`]）。
const AI_EV_DONE_BIT: u64 = 1 << 34;
/// probe 放行事件 E_rel 的用户位（占用登记见 [`USER_SIGNAL_BITS`]）。
const AI_EV_REL_BIT: u64 = 1 << 36;
/// rt_probe 哑 Event 的用户位（R-1，占用登记见 [`USER_SIGNAL_BITS`]——R 线
/// 1<<40 起逐位递增，设计公约 3）。永不置位：唯一醒因 Timeout。
const RT_EV_BIT: u64 = 1 << 40;
/// soakmon 哑 Event 的用户位（S-1，占用登记见 [`USER_SIGNAL_BITS`]——
/// RT_EV_BIT 的续位）。永不置位：唯一醒因 Timeout（活性心跳不是死线，
/// 超时醒 = 正常节拍）。
const SOAK_EV_BIT: u64 = 1 << 41;
/// par_probe 哑 Event 的用户位（S-2b，占用登记见 [`USER_SIGNAL_BITS`]——
/// SOAK_EV_BIT 的续位）。永不置位：唯一醒因 Timeout（soakmon 同款契约）。
const PAR_EV_BIT: u64 = 1 << 42;
/// tlbs 哑 Event 的用户位（S-4 4-4，占用登记见 [`USER_SIGNAL_BITS`]——
/// PAR_EV_BIT 的续位）。永不置位：唯一醒因 Timeout（canary 压测 master 的
/// 栅障/收割轮询节拍——计数面是 CANARY_SLOTS 原子，非事件面）。
const TLBS_EV_BIT: u64 = 1 << 43;

/// ai_demo ↔ ai_probe 握手标志：demo bind 注入表后、睡 E_rel 前置位——probe
/// 只在该窗口内做 clamp 断言（E_done 等待期 demo 同样在队但 eff=0，flag 区分
/// 两窗）。单核 v1 Relaxed 足够（读写都在单核串行语境；S-2 起口径不变——
/// 内核任务全钉 CPU0，读写同核串行保持）。
static AI_BOUND: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// ai_demo 在 ④ `policy::bind` 之后、同一条锁窗里读下的活跃表世代数（0 = 还没绑到）。
/// probe 据此判「窗口内的活跃表还是不是演示那一代」，演示 ⑦ 据此只解自己的表——
/// 见 [`task_ai_probe`] 与 [`task_ai_demo`] 的头注（2026-12-04 ai_probe 探针刀）。
static AI_DEMO_GEN: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// 探针靴 `opt/berry/aitk`（[`AITK_PROBE_NAME`]；tools/boot-probes.sh aitk）在位：演示
/// ④ 绑表之后立刻以「别的写者」的身份再换一次表，造出「窗口内表被顶」的确定条件——
/// berry-power 一类的 COMMIT 平时只在开机期一慢时才撞进这个窗口（2026-12-03 宿主饿住
/// 虚机、2026-12-04 横屏壁纸烘焙两次实证），探针靴把它变成每一靴必撞。缺席零扰动。
static AITK_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// 探针靴里顶上来的「别人的表」：一条谁也对不上的条目（键取任务标签域里不会有的值，
/// 权重 0——只占位，不改任何任务的有效优先级）。
static AITK_TBL: [berry_sched::policy::Entry; 1] = [berry_sched::policy::Entry {
    task_key: 0xA17E_5EED_0000_0001,
    directive: berry_sched::policy::Directive { placement: 0, weight: 0, epp: None },
}];
/// 探针靴的门控键名（tools/fwcfg-keys.toml 在册；注入方 tools/boot-probes.sh aitk）。
const AITK_PROBE_NAME: &str = "opt/berry/aitk";

/// 本靴是不是探针靴（见 [`AITK_ON`]）。
fn aitk_on() -> bool {
    AITK_ON.load(core::sync::atomic::Ordering::Relaxed)
}

/// probe 在窗口内看到了表被顶、走了观测支（探针靴自检据此判，不靠推断）。probe 钉 CPU0、
/// 先写它再放行 E_rel，演示醒来读得到。
static AI_PROBE_TAKEN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// 最近一轮 bench 的均轮 RT（CNTVCT ticks）：pinger 收尾写、demo 醒来读——
/// 单核串行天然有序（先写后 signal、醒来必读到本轮值；S-2 起同核钉 CPU0
/// 口径保持）。
static AI_RT_LAST: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// 两侧各 64 个往返分散在四个固定时间窗内，避免把连续一段宿主抢占误当作
/// 整轮策略开销。所有样本都入均值，全局最小值仍按原 2x 阈值验。没有择优重跑。
static AI_RT_MIN: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// 生产形标记（fw_cfg `opt/berry/noktest` 在席 = true，boot 早期读键置位）：开机路径里的时序自检在生产形只观测不断言——宿主一争用，客机钟（= 墙钟）量出来的 RT 噪声底就被抬高，断言会把启动整靴打死；ktest 形照旧断言（冒烟判据不放宽）。
static PROD_FORM: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// 本靴是不是生产形（见 [`PROD_FORM`]）。
fn prod_form() -> bool {
    PROD_FORM.load(core::sync::atomic::Ordering::Relaxed)
}

/// boot 演示面 ai_demo 已收尾（[`task_ai_demo`] 打 `AIDEMO ok` 之前置位）；门控
/// 压测 master 起舰队前等它——见 [`wait_ai_demo_done`]。
static AI_DEMO_DONE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// ai_demo 这一对确实被 spawn 了（s5c 探针 g1/g2 验证模式下不启动）——没启动的靴
/// [`wait_ai_demo_done`] 直接放行，不空等帽。
static AI_DEMO_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// bench 轮数（fa 128 的一半：两轮 + 探针窗都压在秒级虚拟时间内）。
const AI_ROUNDS: u64 = 64;
const AI_WINDOWS: usize = 4;
const AI_WINDOW_SIZE: u64 = AI_ROUNDS / AI_WINDOWS as u64;
const _: () = assert!(AI_WINDOWS as u64 * AI_WINDOW_SIZE == AI_ROUNDS && AI_WINDOW_SIZE > 0);
static AI_FLOORS: [core::sync::atomic::AtomicU64; AI_WINDOWS] =
    [const { core::sync::atomic::AtomicU64::new(0) }; AI_WINDOWS];

/// pinger 先写均值及各窗数据，再以 Release 发布最小值，E_done 通知之后方可读取。
fn ai_measurement() -> (u64, u64, [u64; AI_WINDOWS]) {
    use core::sync::atomic::Ordering::{Acquire, Relaxed};
    let minimum = AI_RT_MIN.load(Acquire);
    let mean = AI_RT_LAST.load(Relaxed);
    let windows: [u64; AI_WINDOWS] = core::array::from_fn(|i| AI_FLOORS[i].load(Relaxed));
    assert!(windows.iter().all(|&w| w != 0 && w != u64::MAX), "ai_demo: incomplete timing windows");
    assert_eq!(windows.iter().copied().min(), Some(minimum));
    assert!(minimum <= mean);
    (mean, minimum, windows)
}

/// ai_demo 上下文（boot 构造、leak 常驻；spawn arg 单指针携带）。
struct AiDemoCtx {
    /// demo 表：E_done handle（bench 完成等待）。
    h_done: u32,
    /// demo 表：E_rel handle（probe 放行等待）。
    h_rel: u32,
    /// pinger arg（低 32 = bench 表通道 A 端、高 32 = bench 表 E_done）。
    h_ping_arg: usize,
    /// ponger arg（bench 表通道 B 端）。
    h_pong_arg: usize,
    /// bench 对共享表 tag（注入表合法项 key）。
    tag_p: usize,
    /// demo 自己的 tag（注入表越界探针项 key）。
    tag_d: usize,
}

/// 遥测摘要 dump（管线第 1 段）：固定 `tele:` 前缀、`k=v` 空格分隔——host 侧
/// `tools/advisor.py` 的输入面（F6 第一级 schema：切换分型 + 唤醒分型，环内
/// 样本口径）。只读既有环（total/span/last/wake_*），不碰热路径（读点在 demo
/// 任务里，遥测写入的零分配纪律不约束消费侧）。
fn tele_dump() {
    let (mut y, mut p, mut e, mut b) = (0u64, 0u64, 0u64, 0u64);
    for i in 0..crate::telemetry::span() {
        match crate::telemetry::last(i).expect("span 内必有").kind {
            0 => y += 1,
            1 => p += 1,
            2 => e += 1,
            _ => b += 1,
        }
    }
    berry_hal_aarch64::uart_puts(b"tele: sw total=");
    berry_hal_aarch64::uart_put_dec(crate::telemetry::total());
    berry_hal_aarch64::uart_puts(b" span=");
    berry_hal_aarch64::uart_put_dec(crate::telemetry::span() as u64);
    berry_hal_aarch64::uart_puts(b" y=");
    berry_hal_aarch64::uart_put_dec(y);
    berry_hal_aarch64::uart_puts(b" p=");
    berry_hal_aarch64::uart_put_dec(p);
    berry_hal_aarch64::uart_puts(b" e=");
    berry_hal_aarch64::uart_put_dec(e);
    berry_hal_aarch64::uart_puts(b" b=");
    berry_hal_aarch64::uart_put_dec(b);
    berry_hal_aarch64::uart_puts(b"\n");
    let (mut s, mut t) = (0u64, 0u64);
    for i in 0..crate::telemetry::wake_span() {
        match crate::telemetry::wake_last(i).expect("span 内必有").reason {
            crate::telemetry::REASON_SIGNALED => s += 1,
            _ => t += 1,
        }
    }
    berry_hal_aarch64::uart_puts(b"tele: wake total=");
    berry_hal_aarch64::uart_put_dec(crate::telemetry::wake_total());
    berry_hal_aarch64::uart_puts(b" span=");
    berry_hal_aarch64::uart_put_dec(crate::telemetry::wake_span() as u64);
    berry_hal_aarch64::uart_puts(b" sig=");
    berry_hal_aarch64::uart_put_dec(s);
    berry_hal_aarch64::uart_puts(b" tmo=");
    berry_hal_aarch64::uart_put_dec(t);
    berry_hal_aarch64::uart_puts(b"\n");
    // 1.1/S4-b：billing 遥测面——跨域消息计数 + 各域 CPU 时长（非零槽）。
    berry_hal_aarch64::uart_puts(b"tele: billing cross=");
    berry_hal_aarch64::uart_put_dec(crate::telemetry::billing_cross_domain_total());
    for i in 0..crate::telemetry::BILLING_SLOTS {
        let (d, ns) = crate::telemetry::billing_slot_at(i);
        if d != 0 {
            berry_hal_aarch64::uart_puts(b" d");
            berry_hal_aarch64::uart_put_dec(d);
            berry_hal_aarch64::uart_puts(b"=");
            berry_hal_aarch64::uart_put_dec(ns);
            berry_hal_aarch64::uart_puts(b"ns");
        }
    }
    // 1.1/S5.11 freeze 遥测面。
    berry_hal_aarch64::uart_puts(b" freeze=");
    berry_hal_aarch64::uart_put_dec(crate::telemetry::freeze_ok_total());
    berry_hal_aarch64::uart_puts(b"/busy=");
    berry_hal_aarch64::uart_put_dec(crate::telemetry::freeze_busy_total());
    berry_hal_aarch64::uart_puts(b"/thaw=");
    berry_hal_aarch64::uart_put_dec(crate::telemetry::auto_thaw_total());
    berry_hal_aarch64::uart_puts(b"\n");
    // W3-Q6：intent 档位直方 + 通胀计数行（`berry_itally::tally_line` 单源
    // 装配——纯 ASCII 定长缓冲一次写出；advisor.py 摘要行族面，全零表打
    // `none` 省略形）。三帽计数 = 4-3c 既有计数器（borrows/hop/budget），
    // 与档位直方同窗同源——advisor 无需第二数据面。
    {
        let mut line = [0u8; berry_itally::LINE_MAX];
        let n = berry_itally::tally_line(
            crate::telemetry::intent_tally(),
            crate::telemetry::intent_borrows(),
            crate::telemetry::intent_hop_capped_total(),
            crate::telemetry::intent_budget_capped_total(),
            &mut line,
        );
        berry_hal_aarch64::uart_puts(&line[..n]);
    }
}

/// ai_demo 私助：clock_read → wait_one(h, bit, now+cap) → 断言命中 → 清用户
/// 半。清位是复用前提（Event 位不自动清——不清则次轮 poll 秒中，demo 醒着
/// 高优饿死 bench）；4-2 纪律：clear 掩码用用户半全集。
fn ai_wait_ev(h: u32, bit: u64, cap_ns: u64) {
    use crate::syscall::{NR_CLOCK_READ, NR_OBJECT_SIGNAL, NR_OBJECT_WAIT_ONE};
    let mut now: u64 = 0;
    // SAFETY: 本任务内核栈局部变量，活过调用。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "ai_wait_ev: clock_read");
    let mut observed = 0u64;
    // SAFETY: 同上。
    let pobs = core::ptr::addr_of_mut!(observed) as u64;
    assert_eq!(
        svc6(NR_OBJECT_WAIT_ONE as u64, h as u64, bit, now + cap_ns, pobs, 0, 0),
        0,
        "ai_wait_ev: wait（断链超时 -ETIMEDOUT 即 FAIL，fail loud）"
    );
    assert!(observed & bit != 0, "ai_wait_ev: observed 须含请求位");
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, h as u64, crate::handle::SIGNAL_USER_MASK, 0),
        0,
        "ai_wait_ev: 清用户半"
    );
}

/// ai_demo 私助：spawn bench 对（tag_P 表，fa 同序——pong 先入队先睡等，ping
/// 首 send 走快路）。**运行期 spawn 须 IRQ 屏蔽**：boot 期 spawn 天然屏蔽，
/// 运行期 runqueue 链接中途被 tick 抢占 = 半链接表被 pick_next 走——手动包络。
/// S-2 E0 起包络升级 klock_enter/klock_exit（F34，草案 §2.3）。
fn ai_bench_round(ctx: &AiDemoCtx) {
    berry_hal_aarch64::kern_lock::klock_enter();
    berry_sched::spawn_with_tag(task_ai_pong, ctx.h_pong_arg, b"ai_pong", 32, ctx.tag_p);
    berry_sched::spawn_with_tag(task_ai_ping, ctx.h_ping_arg, b"ai_ping", 16, ctx.tag_p);
    berry_hal_aarch64::kern_lock::klock_exit();
}

/// ai_demo（4-6 B 半主角，prio 0，tag_D 私有表）：F1 管线一次走完——①睡
/// 2 slice（boot 期任务先跑、遥测积累）→ ②tele dump → ③bench 轮 1（无表
/// 基线 rt1）→ ④bind 注入表（合法 +8 / 越界 +200 探针；IRQ 屏蔽窗写点）→
/// ⑤睡 E_rel（bind 后睡入 SLEEPQ，PI 尾趟 refresh_effective 经 weight_of 同
/// clamp 把本任务 eff 刷到 0+64——probe 的断言窗口，醒来由 probe signal 放行；
/// 尾趟受 PI 重推门控、门闭时这一步不发生，由 probe 在断言前自刷——见
/// [`task_ai_probe`]）
/// → ⑥bench 轮 2（表在：16+8/32+8=24/40 同层相对序保持；demo 照睡不抢 CPU）
/// → ⑦unbind → ⑧开销断言（F9① 最小兑现：rt2_min ≤ 2×rt1_min——min =
/// 噪声底统计量，均值被宿主争用挤穿先例见 AI_RT_MIN 注释）→
/// ⑨打 `AIDEMO ok`（smoke 第 22 标记）→ exit。
///
/// **表只解自己的**（2026-12-04 ai_probe 探针刀）：④ 绑表之后在同一条锁窗里记下
/// 世代数（[`AI_DEMO_GEN`]）。开机期一慢，④ 到 probe 扫到之间的窗口会与别的写者
/// 撞上——berry-power 的 `policy_bind` 换上它自己的表。撞上了的话：probe 只观测
/// 不断（见 [`task_ai_probe`]）；本任务 ⑦ 走
/// [`berry_sched::policy::restore_stash_if_gen`]，活跃的还是 ④ 那一代才动，不是
/// 就不替别人清表、打一行观测；⑧ 的开销断言以「注入表在场」为前提，表不是自己的
/// 就没有对象，只观测。
///
/// **被自己顶掉的表要还回去**（2026-12-06 berry-power 策略表刀）：④ 走
/// [`berry_sched::policy::bind_stashed`]——绑自己的表之前把在位的表整份留底（同一
/// 条写者锁窗，原子）；⑦ 在位的还是自己那一代时把留底以新世代发布回去（④ 之前
/// 未绑就解回未绑）。此前 ④ 顶掉在位的别人的表、⑦ 只解不还原：生产形里 berry-power
/// 的单发提交先于 ④ 到（它的诊断行在演示的 `policy: reject` 行之前），它的表每一靴
/// 都被顶掉再解掉、之后不回来（它提交一次就 park、不重发）。现在 ⑦ 还原后打一行
/// `policy: stash restored`。确定形的复现与验收走 `opt/berry/aitk` 探针靴
/// （tools/boot-probes.sh aitk），⑨ 之前自检打 `AITK ok`。
extern "C" fn task_ai_demo(arg: usize) -> ! {
    use crate::syscall::{NR_CLOCK_READ, NR_THREAD_SLEEP};
    // SAFETY: ctx 由 boot Box::leak 常驻（活过本任务全程）。
    let ctx = unsafe { &*(arg as *const AiDemoCtx) };
    let freq = berry_hal_aarch64::timer::cntfrq();
    let slice_ns = berry_hal_aarch64::timer::slice_cycles() * 1_000_000_000 / freq;
    let mut now: u64 = 0;
    // SAFETY: 本任务内核栈局部变量，活过调用。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "ai_demo: clock_read");
    // ① 睡 2 slice（bench 对 prio 16/32 严格优先本就先完成，此睡更稳）。
    assert_eq!(
        svc4(NR_THREAD_SLEEP as u64, now + 2 * slice_ns, 0, 0),
        0,
        "ai_demo: thread_sleep 2 slice"
    );
    // ② 遥测 dump（advisor 输入面）。开机双模式 §9：`tele:` 族按 PROD_FORM
    // 门控到 ktest 形（生产形零新增串口行；demo 后续 bench/probe 照跑）。
    if !prod_form() {
        tele_dump();
    }
    // ③ bench 轮 1（无表基线）。
    ai_bench_round(ctx);
    ai_wait_ev(ctx.h_done, AI_EV_DONE_BIT, 100 * 1_000_000_000);
    let (rt1, rt1_min, windows1) = ai_measurement();
    // ④ bind 注入表（advisor.py 产出快照——见 boot 4-6 段与 tools/advisor.py；
    // 表运行期 Box::leak：key 是运行期表指针）。越界项 = 拒收面探针：内核在
    // apply/weight_of 双点夹到 ±64（F9② 单调收窄——夹取是唯一方向，无提权
    // 路径），机器断言交 probe。
    let tbl: &'static [berry_sched::policy::Entry] =
        alloc::boxed::Box::leak(alloc::boxed::Box::new([
            berry_sched::policy::Entry {
                task_key: ctx.tag_p as u64,
                directive: berry_sched::policy::Directive {
                    placement: 0, weight: 8, epp: None,
                },
            },
            berry_sched::policy::Entry {
                task_key: ctx.tag_d as u64,
                directive: berry_sched::policy::Directive {
                    placement: 0, weight: 200, epp: None,
                },
            },
        ]));
    // 写点 IRQ 屏蔽（policy 契约：bind/unbind 仅屏蔽窗——决策路径只读）。
    // S-2 E0 起包络升级 klock_enter/klock_exit（F41，草案 §2.3）。
    // ④-a 留底在位的表再绑自己的（2026-12-06）：生产形里 berry-power 的单发提交先于这一步
    // 到，此前它的表被这一步顶掉、再被 ⑦ 解掉就不回来；留底与绑表同一把写者锁窗，别核
    // 写者插不进「抄」与「绑」之间。⑦ 把留底还回去（见那里的注）。
    berry_hal_aarch64::kern_lock::klock_enter();
    berry_sched::policy::bind_stashed(tbl);
    // ④-b 记下这一代的世代数（锁窗内读——就是刚发布的那一代）：probe 据此判
    // 窗口内的活跃表还是不是自己的，⑦ 据此只解自己的表（2026-12-04）。
    let my_gen = berry_sched::policy::gen();
    AI_DEMO_GEN.store(my_gen, core::sync::atomic::Ordering::Relaxed);
    // 探针靴（tools/boot-probes.sh aitk）：同一条锁窗里紧接着以「别的写者」的身份换
    // 一次表——berry-power 一类 COMMIT 顶在窗口内的确定形（见 [`AITK_ON`] 头注）。
    // 放在窗内：`klock_exit` 之后中断已开，本任务在那里可以被切走，别的写者就挤得进
    // 「绑表」与「顶替」之间（评审清偿，2026-12-04）。世代数取「此刻的加一」而不是
    // 演示那一代的加一：两次取 POLICY_LOCK 之间多核上另核仍可能提交过，钉死会被判
    // 陈旧；被拒就按新读数再试（单核首试必成）。
    let aitk = aitk_on();
    let mut aitk_gen = 0u64;
    if aitk {
        let mut tries = 0u32;
        while !berry_sched::policy::bind_gen(&AITK_TBL, berry_sched::policy::gen() + 1) {
            tries += 1;
            assert!(tries < 4, "aitk: takeover bind kept being refused (demo gen={})", my_gen);
        }
        aitk_gen = berry_sched::policy::gen();
    }
    berry_hal_aarch64::kern_lock::klock_exit();
    // 拒收 trace（demo 侧打——apply 是 IRQ 热路径不得加打印，F9①；机器断言
    // 交 probe 读字段）。
    berry_hal_aarch64::uart_puts(b"  policy: reject w=+200 -> clamp +64 (envelope +-64)\n");
    if aitk {
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"aitk gate on: policy table replaced right after the demo bind (demo gen=");
            berry_hal_aarch64::uart_put_dec(my_gen);
            berry_hal_aarch64::uart_puts(b" takeover gen=");
            berry_hal_aarch64::uart_put_dec(aitk_gen);
            berry_hal_aarch64::uart_puts(b")\n");
        });
    }
    // ⑤ 睡 E_rel：probe 断言窗口（醒来由 probe signal 放行）。
    AI_BOUND.store(true, core::sync::atomic::Ordering::Release);
    ai_wait_ev(ctx.h_rel, AI_EV_REL_BIT, 100 * 1_000_000_000);
    // ⑥ bench 轮 2（表在）。
    ai_bench_round(ctx);
    ai_wait_ev(ctx.h_done, AI_EV_DONE_BIT, 100 * 1_000_000_000);
    let (rt2, rt2_min, windows2) = ai_measurement();
    // ⑦ 还原留底（klock 包络同 ④，F41）。在位的还是 ④ 那一代才动：把 ④ 之前在位的
    // 表以新世代发布回去（④ 之前未绑就解回未绑，同旧的「解自己的表」）。窗口内被别的
    // 写者（berry-power 的 policy_bind）换过表的话，现在在位的是别人的表——不动它、
    // 留底作废（2026-12-04 只解自己的；2026-12-06 由「只解不还原」改成「还原留底」）。
    berry_hal_aarch64::kern_lock::klock_enter();
    let restored = berry_sched::policy::restore_stash_if_gen(my_gen);
    let unbound = restored.is_some();
    let now_gen = berry_sched::policy::gen();
    let now_bound = berry_sched::policy::bound();
    berry_hal_aarch64::kern_lock::klock_exit();
    if !unbound {
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"ai_demo obs: policy table replaced during the bind window (demo gen=");
            berry_hal_aarch64::uart_put_dec(my_gen);
            berry_hal_aarch64::uart_puts(b" now gen=");
            berry_hal_aarch64::uart_put_dec(now_gen);
            berry_hal_aarch64::uart_puts(b"); leaving it bound, overhead assert skipped\n");
        });
    } else if restored == Some(true) {
        // 还原了一张表：活证行（生产形里 berry-power 的表回来说明本刀生效；ASCII——
        // 开机日志字形门只管汉字）。
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"  policy: stash restored (a table was bound before the demo bind; now gen=");
            berry_hal_aarch64::uart_put_dec(now_gen);
            berry_hal_aarch64::uart_puts(b" bound=");
            berry_hal_aarch64::uart_put_dec(now_bound as u64);
            berry_hal_aarch64::uart_puts(b")\n");
        });
    }
    // ⑧ 开销断言（F9① 最小兑现：注入表在场时 bench RT 须同量级——热路径增
    // 量 = 2 条目线性查表 + 权重算术，真开销远低于容差）。**断言面 = min
    // （噪声底统计量）**：均值 rt/rt2 被 2026-11-04 慢夜宿主争用挤穿 2x
    //（rt1=7147 rt2=14589——TCG guest 钟=墙钟，§A110 时敏 flake 族）；64 轮
    // 取 min = 宿主尖峰只污少数轮，min 落在无争用轮 = 真开销估计；真回归
    // = 全轮一致变慢必抬 min，判别力不降。均值仍打印留观测（连续性）；
    // -icount 精确版/真机 p99 随 FAST 线留 G 卡复测。
    assert!(rt1_min > 0, "ai_demo: rt1_min 须非零");
    if !unbound {
        // 表不是自己的：「注入表在场时 bench RT 须同量级」没有对象（第二轮 bench 跑在
        // 别人的表下）——只观测（上面已打行），不断言。
    } else if rt2_min > rt1_min * 2 && prod_form() {
        // 生产形只观测：宿主争用把第二轮的噪声底抬高是环境读数，不是内核回归；行照打、标 obs，启动照常走完。
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"ai_demo obs: post-bind bench RT noise floor not same order (min1=");
            berry_hal_aarch64::uart_put_dec(rt1_min);
            berry_hal_aarch64::uart_puts(b" min2=");
            berry_hal_aarch64::uart_put_dec(rt2_min);
            berry_hal_aarch64::uart_puts(b" rt1=");
            berry_hal_aarch64::uart_put_dec(rt1);
            berry_hal_aarch64::uart_puts(b" rt2=");
            berry_hal_aarch64::uart_put_dec(rt2);
            berry_hal_aarch64::uart_puts(b"); production form observes only, no assert\n");
        });
    } else {
        assert!(
            rt2_min <= rt1_min * 2,
            "ai_demo: 注入后 bench RT 噪声底须同量级（min1={} min2={}，rt1={} rt2={}，windows={:?}/{:?}）",
            rt1_min, rt2_min, rt1, rt2, windows1, windows2
        );
    }
    // 探针靴自检（tools/boot-probes.sh aitk 的断言面）——判的是修法本身要保证的三件事，
    // 不钉死「此刻等于顶替的那一代」：⑦ 没有解（`unbind_if_gen` 回 false）；probe 在窗口内
    // 看到了表被顶、走的是观测支（它置的标志位）；此刻在位的不是演示那一代、且仍有表在
    // 位。世代数只要求「不是演示的」：顶替之后还有别的写者换过表的话，在位的同样不是演示
    // 的那一代——probe 靴里是 probe 自己放行前的第二次顶替（官方跑架的探针靴不带 rootfs，
    // berry-power 不出场；带 rootfs 起探针靴时 berry-power 的单发提交落在顶替之后同理）。
    // 那都是别人的表，留着就对。
    if aitk {
        berry_hal_aarch64::kern_lock::klock_enter();
        let now_gen = berry_sched::policy::gen();
        let still_bound = berry_sched::policy::bound();
        berry_hal_aarch64::kern_lock::klock_exit();
        let probe_saw = AI_PROBE_TAKEN.load(core::sync::atomic::Ordering::Relaxed);
        assert!(
            !unbound && probe_saw && still_bound && now_gen != my_gen,
            "aitk: takeover must be observed (not asserted through) and the foreign table must stay (demo gen={} takeover gen={} now gen={} bound={} probe_saw={} demo_unbound={})",
            my_gen,
            aitk_gen,
            now_gen,
            still_bound as u8,
            probe_saw as u8,
            unbound as u8
        );
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"AITK ok demo_gen=");
            berry_hal_aarch64::uart_put_dec(my_gen);
            berry_hal_aarch64::uart_puts(b" takeover_gen=");
            berry_hal_aarch64::uart_put_dec(aitk_gen);
            berry_hal_aarch64::uart_puts(b" now_gen=");
            berry_hal_aarch64::uart_put_dec(now_gen);
            berry_hal_aarch64::uart_puts(b" probe_observed=1 unbind_skipped=1\n");
        });
        // 探针臂自己的收尾：把在位的表解掉，靴子回到未绑态（与常态一致）。这是探针靴
        // 的清场，不是演示的 ⑦——⑦ 该不该解，上面已经判过了。
        berry_hal_aarch64::kern_lock::klock_enter();
        berry_sched::policy::unbind();
        berry_hal_aarch64::kern_lock::klock_exit();
    }
    // ⑨ 收官标记（smoke 第 22）。G43 拼行（S-2b 副核参与前多核撕行防线）：
    // 整条消息 PRINT_LOCK 内一次拼完。收尾位先于标记置位——门控压测 master
    // 以它为起舰队的序（[`wait_ai_demo_done`]）。
    AI_DEMO_DONE.store(true, core::sync::atomic::Ordering::Release);
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"J AIDEMO ok: rt1=");
        berry_hal_aarch64::uart_put_dec(rt1);
        berry_hal_aarch64::uart_puts(b" rt2=");
        berry_hal_aarch64::uart_put_dec(rt2);
        berry_hal_aarch64::uart_puts(b" min1=");
        berry_hal_aarch64::uart_put_dec(rt1_min);
        berry_hal_aarch64::uart_puts(b" min2=");
        berry_hal_aarch64::uart_put_dec(rt2_min);
        // `clamp=64` 的意思是「夹取执法验过了」；窗口内表被顶时夹取这一验没有对象，
        // 标记如实写——冒烟工具据观测行对账（tools/smoke.sh 断观测行零次）。
        if unbound {
            berry_hal_aarch64::uart_puts(b" clamp=64\n");
        } else {
            berry_hal_aarch64::uart_puts(b" clamp=skipped(table replaced)\n");
        }
    });
    berry_sched::exit_current()
}

/// ai_probe（4-6 B 半验收司机，prio 0，挂第三张私有表）：1 slice 步进重试
/// （≤64 次）等 `AI_BOUND` 窗口内的 ai_demo 在队 → 断言其 `prio_effective
/// == 64` 且 `wait_signals == AI_EV_REL_BIT`（raw 指令 +200、在队字段 64
/// ——内核 clamp 执法的机器活证）→ signal E_rel 放行 → exit。步进重试而非
/// 一次长睡：boot 期任务次序不定，「标记不得建立在时序竞速上」——条件
/// （flag && 在队）满足才前进，窗口由 demo 的 100s 帽保持敞开、预算 64
/// slice ≈ 6.4s 远超最慢轮转。**私有表纪律（4-5 同款，本步实踩）**：probe
/// 是长命睡眠内核任务，睡共享表会被 pi 窗错捐 eff 32（冻结随行、严格优先
/// 反噬 prio-0 轮转）——自己的唤醒周期反而把 ai_demo 的轮次推过自身重试
/// 预算（bisect 实测：demo 第二轮 ~830ms 才到、8×1 slice 预算 ~816ms 先
/// 尽，panic「时序未达」）。挂私有表断根：pi 受捐反查只看自己的表。另
/// for_each_sleeper 契约须 IRQ 屏蔽窗内调用（tick 超时摘队会动睡眠链接，
/// 遍历中接线即扬队）——probe 任务体经 SVC eret 后 IRQ 已解蔽，扫描窗手动
/// 包络（it_probe 未包络属侥幸窗口小；本 probe 扫描最多 64 次不赌）。
///
/// **在队 eff 还是 bind 前的值时由 probe 自刷**：在队者的 eff 睡眠期冻结——
/// pick 侧 `policy::apply` 写不到它，内核侧只有 PI 尾趟 `refresh_effective`
/// （经 `weight_of` 同一处夹取）刷；尾趟受 `pi_recompute_needed` 双零门控，
/// demo 睡下那一刻门闭（开机流量过后即是）就不刷，静场里可以一直不刷。所以
/// 扫到在队 eff 等于 bind 前的值（`max(prio_base, pi_inherited)`）时，probe
/// 在同一锁窗内调一遍同一个写者 `refresh_effective`，再断言 64——断言不
/// 建立在「尾趟恰好先到」上。值既不是 64 也不是 bind 前值、或自刷后仍不是
/// 64，都是夹取失效，当场断。自刷发生过时打一行（常态零行）。
///
/// **窗口内的表不是演示那一代时只观测不断**（2026-12-04 ai_probe 探针刀）：开机期
/// 一慢（虚机被宿主饿住、壁纸烘焙几百毫秒），演示 ④ 绑表之后到 probe 扫到之前的
/// 那一小段窗口就与别的写者撞上——berry-power 的 `policy_bind`（0x83 COMMIT）换上
/// 自己的表，`weight_of` 查不到 ai_demo 的键，自刷只能得 0。这不是夹取失效，是这
/// 张表里没有它。所以扫到在队 eff 不是 64 时先比世代数（演示 ④ 之后记在
/// [`AI_DEMO_GEN`]，与此刻的 `policy::gen()`）：不是同一代就打一行带读数的观测行
/// （演示那一代、此刻那一代、看到的 eff），照常放行 E_rel，不断言；同一靴里演示
/// ⑦ 也只解自己的表（[`task_ai_demo`]）。两种形都只观测——这是「断言的对象已经
/// 不在」，不是时序读数。确定形的复现与验收走 `opt/berry/aitk` 探针靴
/// （tools/boot-probes.sh aitk）：修前的树在那一靴炸在下面第三条断言上；探针靴里本
/// 任务放行之前还会以别的写者的身份再顶一次表（模拟 berry-power 的单发提交落在窗口
/// 后段），演示收尾前的自检据此不钉死世代数。
extern "C" fn task_ai_probe(arg: usize) -> ! {
    use crate::syscall::{NR_CLOCK_READ, NR_OBJECT_SIGNAL, NR_THREAD_SLEEP};
    let h_rel = arg as u32;
    let freq = berry_hal_aarch64::timer::cntfrq();
    let slice_ns = berry_hal_aarch64::timer::slice_cycles() * 1_000_000_000 / freq;
    let mut now: u64 = 0;
    // SAFETY: 本任务内核栈局部变量，活过调用。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    let mut saw = false;
    let mut self_refreshed = false;
    // 窗口内表被别的写者顶过（读数进观测行；见函数头注末段）。
    let (mut taken, mut taken_demo_gen, mut taken_now_gen, mut taken_eff) =
        (false, 0u64, 0u64, 0i32);
    for _ in 0..64u64 {
        if AI_BOUND.load(core::sync::atomic::Ordering::Acquire) {
            // S-2 E0 起扫描包络升级 klock_enter/klock_exit（F40，草案 §2.3
            // ——锁窗等价口径，B16）。
            berry_hal_aarch64::kern_lock::klock_enter();
            berry_sched::for_each_sleeper(|t| {
                match t.name {
                    b"ai_demo" => {
                        saw = true;
                        assert_eq!(t.wait_signals, AI_EV_REL_BIT,
                                   "ai_probe: demo 须睡 E_rel 位（AI_BOUND 窗口）");
                        if t.prio_effective == 64 {
                            return;
                        }
                        // 先核表还是不是演示 ④ 那一代：被别的写者换过就只记读数、不断言。
                        let demo_gen = AI_DEMO_GEN.load(core::sync::atomic::Ordering::Relaxed);
                        let now_gen = berry_sched::policy::gen();
                        if now_gen != demo_gen {
                            taken = true;
                            AI_PROBE_TAKEN.store(true, core::sync::atomic::Ordering::Relaxed);
                            taken_demo_gen = demo_gen;
                            taken_now_gen = now_gen;
                            taken_eff = t.prio_effective;
                            return;
                        }
                        let before_bind = t.prio_base.max(t.pi_inherited);
                        assert_eq!(
                            t.prio_effective, before_bind,
                            "ai_probe: demo 在队 eff 须为夹取后的 64（+200 越界探针）或 bind 前的 {}，实得 {}（demo gen={} now gen={}）",
                            before_bind, t.prio_effective, demo_gen, now_gen
                        );
                        self_refreshed = true;
                        berry_sched::refresh_effective(t);
                        assert_eq!(
                            t.prio_effective, 64,
                            "ai_probe: demo 在队 eff 经 refresh_effective 刷后须为夹取后的 64（+200 越界探针），实得 {}（demo gen={} now gen={}）",
                            t.prio_effective, demo_gen, now_gen
                        );
                    }
                    _ => {}
                }
            });
            berry_hal_aarch64::kern_lock::klock_exit();
            if saw {
                break;
            }
        }
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "ai_probe: clock_read");
        assert_eq!(
            svc4(NR_THREAD_SLEEP as u64, now + slice_ns, 0, 0),
            0,
            "ai_probe: thread_sleep 1 slice（步进重试）"
        );
    }
    if taken {
        // 观测行（两种形都打）：断言的对象——演示自己那张表——已经不在了。
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"ai_probe obs: policy table replaced during the bind window (demo gen=");
            berry_hal_aarch64::uart_put_dec(taken_demo_gen);
            berry_hal_aarch64::uart_puts(b" now gen=");
            berry_hal_aarch64::uart_put_dec(taken_now_gen);
            berry_hal_aarch64::uart_puts(b" eff=");
            berry_hal_aarch64::uart_put_dec(taken_eff as u64);
            berry_hal_aarch64::uart_puts(b"); clamp assert skipped, releasing E_rel\n");
        });
    }
    if saw || !prod_form() {
        assert!(saw, "ai_probe: 64 次重试未见 bind 窗口内的 ai_demo 在队（时序未达）");
    } else {
        // 生产形只观测：重试预算是 64 个切片的墙钟时间，宿主争用下 demo 走到 bind 点可以晚于预算；照常放行 E_rel，启动不断。
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"ai_probe obs: ai_demo not seen in sleepq within 64 retries; production form observes only, releasing E_rel anyway\n");
        });
    }
    if self_refreshed {
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(
                b"ai_probe: in-queue eff was pre-bind; probe ran refresh_effective (PI tail pass had not run)\n");
        });
    }
    // 探针靴的第二次顶替（评审清偿，2026-12-04）：放行之前再以「别的写者」的身份换一次表
    // ——模拟 berry-power 的单发提交落在窗口后段（带 rootfs 的靴里它的 STATUS 读到顶替
    // 之后的那一代，提交再加一，照常被受理）。自检若钉死「此刻等于顶替的那一代」，在
    // 那一靴必炸。
    if aitk_on() {
        berry_hal_aarch64::kern_lock::klock_enter();
        let ok = berry_sched::policy::bind_gen(&AITK_TBL, berry_sched::policy::gen() + 1);
        berry_hal_aarch64::kern_lock::klock_exit();
        assert!(ok, "aitk: second takeover bind refused (gen now={})", berry_sched::policy::gen());
    }
    // 放行：signal E_rel（probe 私有表 handle——与 demo 表同一 ObjRef，跨表互通）。
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, h_rel as u64, 0, AI_EV_REL_BIT),
        0,
        "ai_probe: signal E_rel 放行"
    );
    // 开机验收链收尾（见 [`INTENT_CHAIN_DONE`]）：四个睡眠者都已定格、E_rel 已放行。
    INTENT_CHAIN_DONE.store(true, core::sync::atomic::Ordering::Release);
    berry_sched::exit_current()
}

// ---- R-1：rt_probe（cyclictest 式 oversleep，boot 门控 spawn 块见 main 尾段；
// 设计 = docs/基准与压力测试设计-v1.0.md §10 + 落地实录）----

/// rt_probe 的 fw_cfg 具名项名（门控键——bench.py --rt 专递
/// `-fw_cfg name=opt/berry/rt,string=1`；与 ROOTFS_NAME 同款「两侧对读维护」
/// 纪律，fwcfg.rs 单文件放不下双先例故立此处）。
const RT_PROBE_NAME: &str = "opt/berry/rt";

/// rt_probe 每档样本数（设计 §10 定值 N=32；bench.py --rt 通道期望
/// `RT ok n=96` = 3 档 × 32 与此镜像）。
const RT_SAMPLES: usize = 32;
// 分位秩与 RT_SAMPLES 钉板耦合：p50 = ceil(50·32/100) = 16 → s[15]、
// p99 = ceil(99·32/100) = 32 → s[31]（== max，最近秩的诚实结果）。改样本数
// 须同步重算两秩 + bench.py BENCHRT_RE 的 n=32 字面——编译期拦静默漂移。
const _: () = {
    assert!(RT_SAMPLES == 32, "RT_SAMPLES 变更须同步分位秩与 bench.py 镜像");
};

/// rt_probe（R-1）：三档 δ × 32 样本 oversleep（cyclictest 式绝对周期锚）。
///
/// - δ ∈ {slice/4, slice, 4·slice}（slice_cycles() 单源——短档量定时器精度、
///   长档量轮转排队尾）；**不走 ns 换算**（公约 5：换算舍入会污染被测量）
///   ——睡点直调 `block_current`（`object_wait_one` 的内部形态，SVC 面的
///   ns→vct 折算被绕过，deadline 参数本来就是 CNTVCT 周期）。
/// - deadline 档首锚 `cntvct()+δ`、此后每轮 `+= δ`（绝对周期锚——不随
///   醒来时刻漂移）；**漏整周期再锚（cyclictest overrun 形）**：本样本
///   oversleep ≥ δ（下一周期 deadline 也已成过去 = 结构性追不上）时重锚
///   `deadline = 醒时刻 + δ`。首跑实踩（纯绝对递推版被否的实录）：δ=¼slice
///   < v1 唤醒粒度（超时扫描只在 tick 跑、无 arm-to-deadline——粒度恒
///   1 slice）→ 每轮 lag 增 (slice−δ)、32 轮累计成阶梯：p50=95M/max=193M
///   随样本序线性涨——量出的是**漂移**不是**延迟**（对调度器的错误指控；
///   4·slice 档同 boot 实测 p50=4M = 真实唤醒延迟 ≤1 tick）。再锚后每样本
///   回到「δ 未来请求的唤醒延迟」语义（短档量出的正是定时器粒度本身
///   ——tier-1 p50 ≈ 1 slice 量级是 v1 的诚实答案，arm-to-nearest-deadline（已落地 2026-11-15 oneshot 三件套，R-1 三档塌缩 33×）
///   （优化议程挂账）落地后该值应塌缩，本基准即其验收面）。
/// - oversleep = wake_vct − deadline，`checked_sub` 负值 panic（提前醒 = 再睡
///   循环破损 bug——L0 严格执法，R-0 on_wake 负延迟 panic 同款；正常统计
///   数值零断言，统计归统计）。漏周期样本的 oversleep 按原 deadline 记账
///   （迟到的账记在迟到者头上，不因再锚抹零）。
/// - 包络纪律（task_sleeper 同款，S-2 E0 起升级 klock 包络，F33）：klock_enter
///   → block（睡眠放锁/醒后重取由舞蹈自动）→ 续行（锁窗+IRQ 屏蔽）→ 窗内读
///   wake_vct → klock_exit。
extern "C" fn task_rt_probe(arg: usize) -> ! {
    use berry_sched::WakeReason;
    let s = berry_hal_aarch64::timer::slice_cycles();
    let deltas = [s / 4, s, s * 4];
    let mut samples = [0u64; RT_SAMPLES];
    for &delta in &deltas {
        let mut deadline = berry_hal_aarch64::timer::cntvct() + delta; // 档首锚
        for slot in samples.iter_mut() {
            berry_hal_aarch64::kern_lock::klock_enter();
            let r = berry_sched::block_current(arg, RT_EV_BIT, deadline);
            // **顺序例外（草案 §2.3 rt_probe 行，F33/F42 分工）**：醒后先读
            // wake_vct、后 klock_exit——block_current 返回前舞蹈已重取锁，故
            // wake_vct 读点落在重取之后（单核无争用 CAS 近零且逐样本均匀，
            // 不入 oversleep 样本）；读点与醒点之间零 tick/切换噪声混入
            // （BENCHRT 零噪声契约保持——rt_probe 钉 CPU0、CNTVCT 两核同源
            // 只读无竞争，E29，BENCHRT 基线不漂）。
            let wake_vct = berry_hal_aarch64::timer::cntvct();
            berry_hal_aarch64::kern_lock::klock_exit();
            // 哑 Event 表私有、无人 signal（boot 侧唯一持有者本任务、永不
            // object_signal）——唯一醒因 Timeout；非 Timeout = 跨表 wake 面
            // 破损（wake_matching 按地址精确匹配，误醒只可能来自真 signal）。
            assert!(r == WakeReason::Timeout,
                    "rt_probe: 醒因非 Timeout（哑 Event 永不置位——跨表 wake 面破损）");
            *slot = match wake_vct.checked_sub(deadline) {
                Some(o) => o,
                None => panic!("rt_probe: 负 oversleep（wake={} < deadline={}）= 再睡循环破损",
                               wake_vct, deadline),
            };
            // 漏整周期再锚（cyclictest overrun 形，取舍实录见任务 doc 注）：
            // oversleep ≥ δ = 下轮 deadline 已在过去，纯绝对递推只会积累漂移
            // 阶梯——重锚到醒时刻 + δ，每样本恢复「δ 未来请求」的延迟语义。
            deadline = if *slot >= delta {
                wake_vct + delta
            } else {
                deadline + delta
            };
        }
        samples.sort_unstable(); // core 面板全排序（32 元素，零分配）
        // 分位 = 最近秩 ceil(p·n/100)（user.rs benchwake_percentile 同形）：
        // n=32 → p50=s[15]、p99=s[31]。p99 == max 是 32 样本最近秩 99 分位的
        // 诚实结果（两列同值非 bug，勿为观感改次大值——偏离标准定义）。
        // 档行包络：打印时本任务 prio 8 可能正嵌在 prio 0 矩阵任务的逐字符
        // 打印流中段——G43 拼行（S-2 E0 起 PRINT_LOCK 整条消息原子）消灭
        // IRQ 语境 switches=N 行撕入向量（S-2b 副核参与前同面防线；免费
        // 保险，打印发生在两档采样之间、下一档锚点在打印后才取，零测量污染；
        // BENCHWAKE 先例无包络亦成立）。行 ≤192B（固定段 35B + 4 数值字段
        // 各至多 20 位 = 绝对界 115B）。
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"BENCHRT,delta=");
            berry_hal_aarch64::uart_put_dec(delta);
            berry_hal_aarch64::uart_puts(b",n=");
            berry_hal_aarch64::uart_put_dec(RT_SAMPLES as u64);
            berry_hal_aarch64::uart_puts(b",p50=");
            berry_hal_aarch64::uart_put_dec(samples[15]);
            berry_hal_aarch64::uart_puts(b",p99=");
            berry_hal_aarch64::uart_put_dec(samples[31]);
            berry_hal_aarch64::uart_puts(b",max=");
            berry_hal_aarch64::uart_put_dec(samples[31]);
            berry_hal_aarch64::uart_puts(b"\n");
        });
    }
    // 收尾标记（须在 exit_current 之前——其后是死码，Plan B v0.5 gotcha 同族）；
    // 跑完即退：REAPQ 单条流量（Task Box + 内核栈，帽 32 内），非常驻。
    // n = 3 档 × RT_SAMPLES（wire 面 `RT ok n=96` = bench.py DONE_RT_RE 镜像）。
    // G43 拼行（F33/F42 分工——顺序例外归 wake_vct 读点，打印拼行归此）。
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"RT ok n=");
        berry_hal_aarch64::uart_put_dec((deltas.len() * RT_SAMPLES) as u64);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    berry_sched::exit_current()
}

// ---- CP-06（docs/调度彻底计划-v1.2.md §4.1·首份 A/B 数据面）：loadgen ——
//      A/B 负载生成器探针体（boot 门控 spawn 块见 rt 块后；配置早读块见
//      timer::init 前；报告 = research/调度彻底计划/13-首份AB报告-loadgen.md）----

/// loadgen 的 fw_cfg 具名项名（门控键——A/B 收割专递
/// `-fw_cfg name=opt/berry/loadgen,string=s=<ns>;b=<0|1>`；RT_PROBE_NAME
/// 同款「两侧对读维护」纪律）。独立键、不与 rt/rwake 同 boot 混发（bench
/// 单通道纪律——同 prio 8 探针并跑互相加噪）。
const LOADGEN_PROBE_NAME: &str = "opt/berry/loadgen";

/// loadgen 哑 Event 的用户位（占用登记见 [`USER_SIGNAL_BITS`]——RT_EV_BIT
/// 的续位）。永不置位：唯一醒因 Timeout。
const LG_EV_BIT: u64 = 1 << 52;

/// 测量档 slice 频率（G5 官方覆盖面 [`berry_hal_aarch64::timer::set_slice_hz`]
/// ——产品通道 = bootparams `sched_slice_hz`，探针通道 = fw_cfg 早读直调
/// 同一 setter，init 前单线程契约两侧同守）。缺省 10Hz（100ms 片）的唤醒
/// 量化窗（v1 粒度恒 1 slice——rt_probe 首跑实录）会把 30ms 级 slack 信号
/// 整吃掉；100Hz/10ms 换测量分辨率，四臂同值 = A/B 内部可比。
const LG_SLICE_HZ: u64 = 100;

// —— 工作负载形状（「每类 N 任务 × M ms 级 CPU burst」；窗口对齐 ~1.92s
//    vct：ia 48×40ms = ut 32×60ms）——
/// interactive：N=2 × 48 轮，40ms 周期（4 slice）+ 3ms burst——高频短醒。
const LG_IA_N: usize = 2;
const LG_IA_ROUNDS: usize = 48;
const LG_IA_PERIOD_MS: u64 = 40;
const LG_IA_BURST_MS: u64 = 3;
/// utility：N=2 × 32 轮，60ms 周期（6 slice）+ 8ms burst——低频长 burst。
const LG_UT_N: usize = 2;
const LG_UT_ROUNDS: usize = 32;
const LG_UT_PERIOD_MS: u64 = 60;
const LG_UT_BURST_MS: u64 = 8;
/// burst：N=2 连续 5ms 自旋单元到 END——过载源（单核饱和，竞争面常驻）。
const LG_BU_N: usize = 2;
const LG_BU_UNIT_MS: u64 = 5;
/// 样本槽帽（两类共用；实用量 96/64 之上留余量）。原子槽写免 static mut
/// 面（policy.rs ACTIVE/HAZARD 同款纪律——原子内部可变性免入
/// tools/writable_globals.txt）。
const LG_CAP: usize = 128;

/// A/B 配置（boot 早窗解析 fw_cfg 值落地；spawn 块与任务体读此）。
static LG_SLACK_NS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// b 臂档位（CP-09 EAS M2 四带全开后扩：0 = 无 intent 基线 / 1 = 两带
///（sleeper 落 interactive/utility——13/14 号口径）/ 2 = 四带（过载源
/// lg_bu 改落 BACKGROUND 带——18 号四带复测轴；LC 带本探针无对应
/// 载荷，留带专项）。
static LG_BAND_ARM: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
static LG_ARMED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// 采样面：写方 = 本类 sleeper（游标 fetch_add 单赢家槽写，Relaxed 纯计数
/// 不通信）；读方 = master（全部 sleeper exit 后——活跃计数 Release 写 /
/// Acquire 读对序发布，读在序之后必见全量槽）。
static LG_IA_CURSOR: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static LG_IA_SAMPLES: [core::sync::atomic::AtomicU64; LG_CAP] =
    [const { core::sync::atomic::AtomicU64::new(0) }; LG_CAP];
static LG_IA_DONE: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static LG_UT_CURSOR: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static LG_UT_SAMPLES: [core::sync::atomic::AtomicU64; LG_CAP] =
    [const { core::sync::atomic::AtomicU64::new(0) }; LG_CAP];
static LG_UT_DONE: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static LG_BU_DONE: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
/// burst 吞吐面：完成 5ms 自旋单元计数（窗口归一在 master 侧）。
static LG_BU_UNITS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// 过载源收工旗（master 在 sleepers 全收后置——Release 发布）。
static LG_END: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// sleeper 等待键静态传递槽（spawn arg 已满走静态槽——RX_EV_H 同款惯例；
/// boot 写入先于一切任务）。下标 = sleeper 槽位（0/1=ia，2/3=ut）。
static LG_SLEEP_EV: [core::sync::atomic::AtomicUsize; 4] =
    [const { core::sync::atomic::AtomicUsize::new(0) }; 4];

/// ms → CNTVCT 周期换算（cntfrq 现读；62.5MHz 下 1ms = 62500 周期）。
fn lg_ms_cycles(ms: u64) -> u64 {
    ms * berry_hal_aarch64::timer::cntfrq() / 1000
}

/// 解析 loadgen 配置值 `s=<u64>,b=<0|1>`（fw_cfg string 字节；严格拒面）。
fn lg_parse_cfg(b: &[u8]) -> Option<(u64, u8)> {
    let s = core::str::from_utf8(b).ok()?.trim_end();
    let (a, c) = s.split_once(';')?;
    let band = match c.strip_prefix("b=")? {
        "0" => 0,
        "1" => 1,
        "2" => 2, // 四带全开臂（CP-09 EAS M2 后：burst→BACKGROUND 带——18 号复测轴）
        _ => return None,
    };
    Some((a.strip_prefix("s=")?.parse().ok()?, band))
}

/// loadgen sleeper 载荷（ia/ut 共体）：arg = 槽位（0/1=ia、2/3=ut）。每轮 =
/// 睡到绝对周期锚（oversleep = 唤醒→运行延迟样本：tick 粒度 + 排队 +
/// 〔slack 臂〕LATE-only 顺延）→ M ms CPU burst → 锚推进（漏周期再锚，
/// rt_probe 同律）。b 臂的 intent 在 spawn 侧落（spawn_intent / plain
/// spawn）；slack 在 block_current 内核面按 intent 生效——任务体零配置
/// 分支（两臂同一代码路径 = A/B 可归因）。
extern "C" fn task_lg_slp(arg: usize) -> ! {
    use berry_sched::{block_current, exit_current, WakeReason};
    let (rounds, period, burst, done, cursor, samples) = if arg >= 2 {
        (
            LG_UT_ROUNDS,
            lg_ms_cycles(LG_UT_PERIOD_MS),
            lg_ms_cycles(LG_UT_BURST_MS),
            &LG_UT_DONE,
            &LG_UT_CURSOR,
            &LG_UT_SAMPLES,
        )
    } else {
        (
            LG_IA_ROUNDS,
            lg_ms_cycles(LG_IA_PERIOD_MS),
            lg_ms_cycles(LG_IA_BURST_MS),
            &LG_IA_DONE,
            &LG_IA_CURSOR,
            &LG_IA_SAMPLES,
        )
    };
    let ev = LG_SLEEP_EV[arg].load(core::sync::atomic::Ordering::Relaxed);
    let mut deadline = berry_hal_aarch64::timer::cntvct() + period; // 档首锚
    for _ in 0..rounds {
        berry_hal_aarch64::kern_lock::klock_enter();
        let r = block_current(ev, LG_EV_BIT, deadline);
        // rt_probe 顺序例外同款：醒后先读 wake_vct、后 klock_exit。
        let wake_vct = berry_hal_aarch64::timer::cntvct();
        berry_hal_aarch64::kern_lock::klock_exit();
        assert!(r == WakeReason::Timeout, "lg_slp: 醒因非 Timeout（哑 Event 永不置位）");
        // 样本 = 唤醒→运行延迟（saturating 口径同 test_hdr_wake——死码防御）。
        let lat = wake_vct.saturating_sub(deadline);
        let slot = cursor.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        if slot < samples.len() {
            samples[slot].store(lat, core::sync::atomic::Ordering::Relaxed);
        }
        // CPU burst：M ms 受控自旋（本周期的工作量；片内可被 tick 抢占）。
        let burst_end = berry_hal_aarch64::timer::cntvct() + burst;
        while berry_hal_aarch64::timer::cntvct() < burst_end {
            core::hint::spin_loop();
        }
        // 绝对锚推进 + 漏周期再锚（cyclictest overrun 形——rt_probe 取舍实录）。
        deadline = if lat >= period { wake_vct + period } else { deadline + period };
    }
    done.fetch_add(1, core::sync::atomic::Ordering::Release);
    exit_current()
}

/// loadgen burst 载荷：连续 5ms 自旋单元到 END（过载源——竞争面常驻，
/// 单核饱和；吞吐面 = 完成单元数，窗口归一在 master）。
extern "C" fn task_lg_bu(_arg: usize) -> ! {
    use berry_sched::exit_current;
    let unit = lg_ms_cycles(LG_BU_UNIT_MS);
    while !LG_END.load(core::sync::atomic::Ordering::Acquire) {
        let e = berry_hal_aarch64::timer::cntvct() + unit;
        while berry_hal_aarch64::timer::cntvct() < e {
            core::hint::spin_loop();
        }
        LG_BU_UNITS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    }
    LG_BU_DONE.fetch_add(1, core::sync::atomic::Ordering::Release);
    exit_current()
}

/// 分位统计（最近秩 ceil(p·n/100)，rt_probe 同形；拷贝排序面 1KB 栈）。
struct LgStats {
    min: u64,
    p50: u64,
    p99: u64,
    max: u64,
}
fn lg_stats(samples: &[core::sync::atomic::AtomicU64; LG_CAP], n: usize) -> LgStats {
    let mut v = [0u64; LG_CAP];
    let n = n.min(LG_CAP);
    for i in 0..n {
        v[i] = samples[i].load(core::sync::atomic::Ordering::Relaxed);
    }
    v[..n].sort_unstable();
    let rank = |p: u64| ((p * n as u64 + 99) / 100).saturating_sub(1) as usize;
    LgStats { min: v[0], p50: v[rank(50)], p99: v[rank(99)], max: v[n - 1] }
}

/// loadgen master：等 sleeper 全收（阶段 1）→ END 收 burst（阶段 2）→
/// 分位收割 + 机器可读行（阶段 3）→ 退（REAPQ 单条流量，rt_probe 同款）。
/// 20ms 轮询块让 CPU 给载荷；哑 Event 唯一醒因 Timeout，返回值不判——
/// 轮询谓词在计数。
extern "C" fn task_lg_master(arg: usize) -> ! {
    use berry_sched::{block_current, exit_current};
    let t0 = berry_hal_aarch64::timer::cntvct();
    while LG_IA_DONE.load(core::sync::atomic::Ordering::Acquire) < LG_IA_N
        || LG_UT_DONE.load(core::sync::atomic::Ordering::Acquire) < LG_UT_N
    {
        let dl = berry_hal_aarch64::timer::cntvct() + lg_ms_cycles(20);
        berry_hal_aarch64::kern_lock::klock_enter();
        block_current(arg, LG_EV_BIT, dl);
        berry_hal_aarch64::kern_lock::klock_exit();
    }
    LG_END.store(true, core::sync::atomic::Ordering::Release);
    while LG_BU_DONE.load(core::sync::atomic::Ordering::Acquire) < LG_BU_N {
        let dl = berry_hal_aarch64::timer::cntvct() + lg_ms_cycles(20);
        berry_hal_aarch64::kern_lock::klock_enter();
        block_current(arg, LG_EV_BIT, dl);
        berry_hal_aarch64::kern_lock::klock_exit();
    }
    let t1 = berry_hal_aarch64::timer::cntvct();
    // 收割：n = 类任务数 × 轮数（96/64；p99 = 最近秩——n<100 时与 max 重合
    // 是样本量的诚实上界，勿为观感改次大值，rt_probe 同注）。
    let ia_n = (LG_IA_N * LG_IA_ROUNDS).min(LG_CAP);
    let ut_n = (LG_UT_N * LG_UT_ROUNDS).min(LG_CAP);
    let ia = lg_stats(&LG_IA_SAMPLES, ia_n);
    let ut = lg_stats(&LG_UT_SAMPLES, ut_n);
    let units = LG_BU_UNITS.load(core::sync::atomic::Ordering::Relaxed);
    let span = t1.saturating_sub(t0);
    let span_ms = span / (berry_hal_aarch64::timer::cntfrq() / 1000);
    let units_per_s = if span_ms > 0 { units * 1000 / span_ms } else { 0 };
    // 行 ≤192B 包络（G43 拼行——PRINT_LOCK 整条消息原子，BENCHRT 同款）。
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"LG ia min=");
        berry_hal_aarch64::uart_put_dec(ia.min);
        berry_hal_aarch64::uart_puts(b" p50=");
        berry_hal_aarch64::uart_put_dec(ia.p50);
        berry_hal_aarch64::uart_puts(b" p99=");
        berry_hal_aarch64::uart_put_dec(ia.p99);
        berry_hal_aarch64::uart_puts(b" max=");
        berry_hal_aarch64::uart_put_dec(ia.max);
        berry_hal_aarch64::uart_puts(b" n=");
        berry_hal_aarch64::uart_put_dec(ia_n as u64);
        berry_hal_aarch64::uart_puts(b"\n");
        berry_hal_aarch64::uart_puts(b"LG ut min=");
        berry_hal_aarch64::uart_put_dec(ut.min);
        berry_hal_aarch64::uart_puts(b" p50=");
        berry_hal_aarch64::uart_put_dec(ut.p50);
        berry_hal_aarch64::uart_puts(b" p99=");
        berry_hal_aarch64::uart_put_dec(ut.p99);
        berry_hal_aarch64::uart_puts(b" max=");
        berry_hal_aarch64::uart_put_dec(ut.max);
        berry_hal_aarch64::uart_puts(b" n=");
        berry_hal_aarch64::uart_put_dec(ut_n as u64);
        berry_hal_aarch64::uart_puts(b"\n");
        berry_hal_aarch64::uart_puts(b"LG bu units=");
        berry_hal_aarch64::uart_put_dec(units);
        berry_hal_aarch64::uart_puts(b" span_ms=");
        berry_hal_aarch64::uart_put_dec(span_ms);
        berry_hal_aarch64::uart_puts(b" units_per_s=");
        berry_hal_aarch64::uart_put_dec(units_per_s);
        berry_hal_aarch64::uart_puts(b"\n");
        berry_hal_aarch64::uart_puts(b"LOADGEN ok\n");
    });
    exit_current()
}

// ---- CP-14 修订项：PI 三任务链延迟探针（spawn 块见上方 loadgen 块后；
//      配置早读见 timer::init 前；报告 = research/调度彻底计划/
//      17-PI三任务链延迟.md）----

/// 探针的 fw_cfg 具名项名（LOADGEN_PROBE_NAME 同款「两侧对读维护」纪律）。
const PILAT_PROBE_NAME: &str = "opt/berry/pilat";

/// 测量档 slice 频率（LG_SLICE_HZ 同值同因——100Hz/10ms 换唤醒量化分辨率；
/// 缺省 10Hz 的 100ms 量化窗会吃掉 30ms 级链周期信号）。
const PILAT_SLICE_HZ: u64 = 100;

/// 轮数（样本量；p99 = 最近秩——n<100 时与 max 重合是诚实上界）。
const PILAT_ROUNDS: usize = 40;
/// 低优 driver 周期（每轮链生产间隔 = 测量节拍器；> slice 保证量化窗不吃
/// 周期信号）。
const PILAT_PERIOD_MS: u64 = 30;
/// 开跑宽限（PI/INTENT/FAST/AIDEMO 等 boot 验收对收尾——16/32 档若在
/// 测量窗内会以同权 FIFO 加噪）。
const PILAT_GRACE_MS: u64 = 1000;
/// 干扰者起转延迟（pl_low 首跑窗：读钟 + 落座首轮睡眠。无此窗 pl_low
///（prio 0）永不首跑 = 探针挂死——inf(8) 恒压 prio 0）。
const PILAT_INF_DELAY_MS: u64 = 100;
/// 每轮 wait 帽（链断 = 超时 -ETIMEDOUT → 断言红，fail loud）。
const PILAT_CAP_MS: u64 = 10_000;

/// 探针武装位（早读置位 / spawn 块消费）。
static PILAT_ARMED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// 收工旗（hi 统计完置位；inf 自旋出口）。
static PILAT_END: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// 低/中收工计数（Release 写 / hi Acquire 等待——序发布同 LG_DONE 族）。
static PILAT_LOW_DONE: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static PILAT_MID_DONE: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
/// 链解析时间戳（ns；写方 = 对应任务 send 前一刻，读方 = hi 统计段）。
static PILAT_LO_SEND: [core::sync::atomic::AtomicU64; PILAT_ROUNDS] =
    [const { core::sync::atomic::AtomicU64::new(0) }; PILAT_ROUNDS];
static PILAT_MID_SEND: [core::sync::atomic::AtomicU64; PILAT_ROUNDS] =
    [const { core::sync::atomic::AtomicU64::new(0) }; PILAT_ROUNDS];

/// pl_low（prio 0，持 endB_s:SEND——「锁」持有者/链尾）：每轮睡到绝对锚
///（grace + (r+1)·period——CS 周期模拟）→ 记 send 前时刻 → 发一条原料
///（唤醒 mid）。醒时 PI 链已建（hi/mid 双双挂队）→ eff 32 → preempt
/// inf(8) 即刻出选 = 被测机制；无 PI 则被 inf 压后 = 无界反转反例。
extern "C" fn task_pilat_low(arg: usize) -> ! {
    use crate::syscall::{NR_CHANNEL_SEND, NR_CLOCK_READ, NR_THREAD_SLEEP};
    let h_b_s = arg as u32;
    let work = *b"PLW\0";
    let mut now: u64 = 0;
    // SAFETY: svc 同步异常；now 为本任务私有栈变量（内核高半）。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "pl_low: clock_read");
    let t0 = now;
    let period_ns = PILAT_PERIOD_MS * 1_000_000;
    let grace_ns = PILAT_GRACE_MS * 1_000_000;
    for r in 0..PILAT_ROUNDS {
        let d = t0 + grace_ns + (r as u64 + 1) * period_ns;
        assert_eq!(svc4(NR_THREAD_SLEEP as u64, d, 0, 0), 0,
                   "pl_low: thread_sleep 第 {} 轮（CS 周期）", r + 1);
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "pl_low: clock_read");
        PILAT_LO_SEND[r].store(now, core::sync::atomic::Ordering::Relaxed);
        assert_eq!(svc6(NR_CHANNEL_SEND as u64, h_b_s as u64,
                        work.as_ptr() as u64, 4, 0, 0, 0), 0,
                   "pl_low: send 原料第 {} 轮（唤醒 mid）", r + 1);
    }
    PILAT_LOW_DONE.store(1, core::sync::atomic::Ordering::Release);
    berry_sched::exit_current()
}

/// pl_mid（prio 16，链中继）：wait_one(endB_c:READABLE) 等原料（donor——
/// 受捐对象 = 持 endB_s 的 pl_low）→ recv → 记 reply 前时刻 → send 回复
///（唤醒 pl_hi）。持 endA_s:SEND = pl_hi 的受捐面；醒后形 B 环上保 32。
extern "C" fn task_pilat_mid(arg: usize) -> ! {
    use crate::syscall::{NR_CHANNEL_RECV, NR_CHANNEL_SEND, NR_CLOCK_READ, NR_OBJECT_WAIT_ONE};
    let h_b_c = arg as u32;
    let h_a_s = (arg >> 32) as u32;
    let reply = *b"PLR\0";
    let mut now: u64 = 0;
    // SAFETY: 同 pl_low。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    let mut observed: u64 = 0;
    let pobs = core::ptr::addr_of_mut!(observed) as u64;
    let mut buf = [0u8; 8];
    let mut hs = [0u32; 4];
    let (mut n, mut nh): (u64, u64);
    for r in 0..PILAT_ROUNDS {
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "pl_mid: clock_read");
        assert_eq!(svc6(NR_OBJECT_WAIT_ONE as u64, h_b_c as u64,
                        crate::handle::SIGNAL_READABLE,
                        now + PILAT_CAP_MS * 1_000_000, pobs, 0, 0), 0,
                   "pl_mid: wait 原料第 {} 轮（超时 = 链断）", r + 1);
        assert!(observed & crate::handle::SIGNAL_READABLE != 0,
                "pl_mid: observed 须含 READABLE");
        n = 8;
        nh = 4;
        assert_eq!(svc6(NR_CHANNEL_RECV as u64, h_b_c as u64, buf.as_mut_ptr() as u64,
                        core::ptr::addr_of_mut!(n) as u64, hs.as_mut_ptr() as u64,
                        core::ptr::addr_of_mut!(nh) as u64, 0), 0,
                   "pl_mid: recv 原料第 {} 轮", r + 1);
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "pl_mid: clock_read");
        PILAT_MID_SEND[r].store(now, core::sync::atomic::Ordering::Relaxed);
        assert_eq!(svc6(NR_CHANNEL_SEND as u64, h_a_s as u64,
                        reply.as_ptr() as u64, 4, 0, 0, 0), 0,
                   "pl_mid: send 回复第 {} 轮（唤醒 pl_hi）", r + 1);
    }
    PILAT_MID_DONE.store(1, core::sync::atomic::Ordering::Release);
    berry_sched::exit_current()
}

/// pl_inf（prio 8，干扰者）：起转延迟后长自旋至收工旗——「无 PI 时低优
/// 持有者被中优干扰者压后 = 无界反转」的反例源；PI 生效时被链头 32 档
/// 恒压（每跳解锁即刻 preempt）。
extern "C" fn task_pilat_inf(_arg: usize) -> ! {
    use crate::syscall::{NR_CLOCK_READ, NR_THREAD_SLEEP};
    let mut now: u64 = 0;
    // SAFETY: 同 pl_low。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "pl_inf: clock_read");
    assert_eq!(svc4(NR_THREAD_SLEEP as u64,
                    now + PILAT_INF_DELAY_MS * 1_000_000, 0, 0), 0,
               "pl_inf: 起转延迟（pl_low 首跑窗）");
    while !PILAT_END.load(core::sync::atomic::Ordering::Acquire) {
        core::hint::spin_loop();
    }
    berry_sched::exit_current()
}

/// pl_hi（prio 32，链头 donor + 报告者）：grace 宽限后进入测量环——每轮
/// 记 t_req（入 wait 前）→ wait_one(endA_c:READABLE) 睡（阻塞 = 请求入队，
/// PI 边即刻闭合）→ 被回复唤醒 → recv → 记 t_grant；lat = t_grant − t_req。
/// 全轮完成后有界等低/中收工（自旋会被片到时 tick 切开让它们退场）→
/// 统计 + 界断言（max ≤ period + 6×slice）+ 串口四行 → 置 END → 退。
extern "C" fn task_pilat_hi(arg: usize) -> ! {
    use crate::syscall::{NR_CHANNEL_RECV, NR_CLOCK_READ, NR_OBJECT_WAIT_ONE, NR_THREAD_SLEEP};
    let h_a_c = arg as u32;
    let mut now: u64 = 0;
    // SAFETY: 同 pl_low。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "pl_hi: clock_read");
    let grace_ns = PILAT_GRACE_MS * 1_000_000;
    assert_eq!(svc4(NR_THREAD_SLEEP as u64, now + grace_ns, 0, 0), 0,
               "pl_hi: 宽限睡眠（boot 验收对收尾）");
    let mut observed: u64 = 0;
    let pobs = core::ptr::addr_of_mut!(observed) as u64;
    let mut buf = [0u8; 8];
    let mut hs = [0u32; 4];
    let (mut n, mut nh): (u64, u64);
    let mut lat = [0u64; PILAT_ROUNDS];
    let mut t_grant = [0u64; PILAT_ROUNDS];
    for r in 0..PILAT_ROUNDS {
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "pl_hi: clock_read");
        let t_req = now;
        assert_eq!(svc6(NR_OBJECT_WAIT_ONE as u64, h_a_c as u64,
                        crate::handle::SIGNAL_READABLE,
                        t_req + PILAT_CAP_MS * 1_000_000, pobs, 0, 0), 0,
                   "pl_hi: wait 回复第 {} 轮（超时 = 链断/反转未闭合）", r + 1);
        assert!(observed & crate::handle::SIGNAL_READABLE != 0,
                "pl_hi: observed 须含 READABLE");
        n = 8;
        nh = 4;
        assert_eq!(svc6(NR_CHANNEL_RECV as u64, h_a_c as u64, buf.as_mut_ptr() as u64,
                        core::ptr::addr_of_mut!(n) as u64, hs.as_mut_ptr() as u64,
                        core::ptr::addr_of_mut!(nh) as u64, 0), 0,
                   "pl_hi: recv 回复第 {} 轮", r + 1);
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "pl_hi: clock_read");
        t_grant[r] = now;
        lat[r] = now.saturating_sub(t_req);
    }
    // 收工序（r1-r3 实跑定谳的形态）：环因果完备——LO_SEND[r]/MID_SEND[r]
    // 在「产生 hi 第 r 轮 grant 的那次 send」之前落账（store→send→wake→
    // hi 续行，同核上下文切换为界），hi 走完第 40 轮即可全量读环，**不等**
    // 低/中的 DONE 旗：三任务尾段（DONE.store+exit）须等 hi 让出 CPU 才
    // 跑——hi 自旋等旗 = 检查点外的最高 eff 垄断（tick 重选恒 hi），
    // 且 inf(8) 恒压回落到 0 的 pl_low——r1 实跑即此挂死。正序 = 统计 →
    // 断言 → 串口 → 置 END（inf 自旋出口读它）→ 退场；随后 mid(16) 续
    // 行收尾、inf 见 END 退出、pl_low(0) 终选——全链自然解。
    /// 最近秩分位（permille 千分位；v 已升序——拷贝排序面 320B 栈）。
    fn pct(v: &[u64], permille: u64) -> u64 {
        let rank = ((permille * v.len() as u64 + 999) / 1000).clamp(1, v.len() as u64);
        v[(rank - 1) as usize]
    }
    let period_ns = PILAT_PERIOD_MS * 1_000_000;
    let slice_ns = 1_000_000_000 / PILAT_SLICE_HZ;
    lat.sort_unstable();
    let (mn, p50, p99, mx) = (lat[0], pct(&lat, 500), pct(&lat, 990), lat[PILAT_ROUNDS - 1]);
    assert!(lat.iter().all(|l| *l >= 1_000),
            "PILAT：lat 值域须 ≥1µs（零延迟 = 未真阻塞）");
    assert!(p50 >= period_ns / 2,
            "PILAT：p50 须 ≥ period/2（poll-hit = 同步破绽）");
    assert!(mx <= period_ns + 6 * slice_ns,
            "PILAT：max 须 ≤ period+6×slice（{}ns > 界 {}ns——链延迟越界）",
            mx, period_ns + 6 * slice_ns);
    // 链解析分量：低优 send → 高优 grant（两跳 + 调度开销 = 界的动态半边）。
    let mut res = [0u64; PILAT_ROUNDS];
    for r in 0..PILAT_ROUNDS {
        let lo = PILAT_LO_SEND[r].load(core::sync::atomic::Ordering::Acquire);
        assert!(lo > 0 && t_grant[r] >= lo, "PILAT：res[{}] 时序破绽", r);
        res[r] = t_grant[r] - lo;
    }
    res.sort_unstable();
    let (res_p50, res_p99) = (pct(&res, 500), pct(&res, 990));
    // 串口四行（G43 拼行包络；µs = ns/1000）。
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"PILAT lat min=");
        berry_hal_aarch64::uart_put_dec(mn / 1000);
        berry_hal_aarch64::uart_puts(b" p50=");
        berry_hal_aarch64::uart_put_dec(p50 / 1000);
        berry_hal_aarch64::uart_puts(b" p99=");
        berry_hal_aarch64::uart_put_dec(p99 / 1000);
        berry_hal_aarch64::uart_puts(b" max=");
        berry_hal_aarch64::uart_put_dec(mx / 1000);
        berry_hal_aarch64::uart_puts(b" n=");
        berry_hal_aarch64::uart_put_dec(PILAT_ROUNDS as u64);
        berry_hal_aarch64::uart_puts(b" us\n");
        berry_hal_aarch64::uart_puts(b"PILAT res p50=");
        berry_hal_aarch64::uart_put_dec(res_p50 / 1000);
        berry_hal_aarch64::uart_puts(b" p99=");
        berry_hal_aarch64::uart_put_dec(res_p99 / 1000);
        berry_hal_aarch64::uart_puts(b" us (low_send-hi_grant)\n");
        berry_hal_aarch64::uart_puts(b"PILAT bound period_us=");
        berry_hal_aarch64::uart_put_dec(PILAT_PERIOD_MS * 1000);
        berry_hal_aarch64::uart_puts(b" slice_us=");
        berry_hal_aarch64::uart_put_dec(slice_ns / 1000);
        berry_hal_aarch64::uart_puts(b" max_cap_us=");
        berry_hal_aarch64::uart_put_dec((period_ns + 6 * slice_ns) / 1000);
        berry_hal_aarch64::uart_puts(b"\n");
        berry_hal_aarch64::uart_puts(b"PILAT ok\n");
    });
    PILAT_END.store(true, core::sync::atomic::Ordering::Release);
    berry_sched::exit_current()
}

// ---- 04 号审计附记一（2026-11-17）：S5-c deadline 解冻端到端复活链探针
//      （spawn 块见上方 pilat 块后；配置早读见 timer::init 前）----
// 判读法：`S5C-DLP ok stalls=N iters=M`（N≥2）= 复活链实证——每次确认
// stall 的检测都发生在复活后（冻死的任务读不了钟），N≥2 即 ≥2 轮「燃尽
// →限流→周期到→解冻→复活」；`S5C-DLP FAIL dl-frozen iters=M` = 附记一
// 缺陷形态复现（dl 改档后燃尽即冻死、生产面永久不可出选——由 fair 陪跑
// 看门狗代报）；`S5C-DLP FAIL cap iters=M` = 帽到而链未证的中间态（fail
// loud）。探针写在修复未合入的树上也能编译，跑出 FAIL dl-frozen 正是探针
// 的意义。探针是手动验证仪器非 smoke 门：FAIL 不 panic，判读靠人 grep 行。
// ok 行另带时间归一读数（run/seg1/segmax/stN/vdN，CNTVCT 周期口径）——
// 只在 `-icount shift=1,sleep=off` 下有定量意义（同树两跑逐位同）；未开
// -icount 时 iters 随宿主速度变，不作时长依据。字段释义与定标读数见
// S5C_BUDGET_MS 注。
// 判读注意两条（审查轮补）：① FAIL dl-frozen 在 TCG 下有假报面——guest
// 钟=墙钟（TCG 载荷 deadline 竞速判例），宿主停顿/重度争用 ≥3×period 时
// iters 静态可超限，修复生效的树也会打该行：复跑分辨，勿单跑定谳；② 勿
// 与 pilat/LOADGEN 同 boot 共开——s5c_dl 顶带（PRIO_DEADLINE）垄断同窗
// 会污染彼探针测量（本探针独立 boot 跑）。
// 验证模式两档（arm_slice 收紧刀补审 2026-11-24；值面三值，早读处解析）：
// 键缺席或值非 g1/g2（含手递 `string=1`）= 缺省形态——键缺席指令流逐位
// 不变；键在时只多一次早读值读（timer::init 前），测量环与读数不变；
// `g1` = 续跑补臂与出选自选中补臂的端到端读数（保留 dl/fair，另 spawn
// 三个注入者 s5c_i0/i1/i2——见 task_s5c_inj 注与 S5C-G1、S5C-G1S 行）；
// `g2` = 授片后复收紧的端到端读数（不 spawn dl/fair，改 spawn 两自旋者与
// 被量睡眠者——见 task_s5c_g2s 注与 S5C-G2 行）。两档读数只在 `-icount
// shift=1,sleep=off`、不带 rootfs、不与 pilat/loadgen/sbench 同 boot 下有
// 定量意义；判读走两树对拍（现行树对「现行树 + 839c40be 的 sched.rs」）。
// 两档下开机日志不出现 `AIDEMO ok`——AI 演示对在这两档不启动（原因见其
// spawn 块注），属预期，不是缺标记。

/// 探针的 fw_cfg 具名项名（PILAT_PROBE_NAME 同款「两侧对读维护」纪律；
/// 手跑专递 `-fw_cfg name=opt/berry/s5cprobe,string=1`，验证模式把值换成
/// `g1` 或 `g2`）。
const S5C_PROBE_NAME: &str = "opt/berry/s5cprobe";

/// 探针模式取值（S5C_MODE；arm_slice 收紧刀补审 2026-11-24）：缺省形态、
/// g1 验证模式、g2 验证模式。
const S5C_MODE_DEF: u8 = 0;
const S5C_MODE_G1: u8 = 1;
const S5C_MODE_G2: u8 = 2;

/// 探针值面解析（arm_slice 收紧刀补审 2026-11-24）：键缺席或读失败 → 缺省
/// 形态；值 `g1`/`g2` → 对应模式；其余（含手递 `1`、空值、超长）→ 缺省
/// 形态——键在即武装不变，值面只选模式（demo_face_on 同款 fail-open）。
fn s5c_probe_mode() -> u8 {
    use berry_hal_aarch64::fwcfg;
    let e = match fwcfg::find_file(S5C_PROBE_NAME) {
        Some(e) => e,
        None => return S5C_MODE_DEF,
    };
    if e.size == 0 || e.size > 8 {
        return S5C_MODE_DEF;
    }
    let mut buf = [0u8; 8];
    if !fwcfg::read_to(&e, &mut buf[..e.size as usize]) {
        return S5C_MODE_DEF;
    }
    let s = core::str::from_utf8(&buf[..e.size as usize]).unwrap_or("");
    let s = s.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
    match s {
        "g1" => S5C_MODE_G1,
        "g2" => S5C_MODE_G2,
        _ => S5C_MODE_DEF,
    }
}

/// deadline 周期（≥ 4 tick @ 缺省 10Hz——period ≥ 4 tick 量化可容，故本
/// 探针不动 set_slice_hz）。
const S5C_PERIOD_MS: u64 = 400;
/// 每期预算（CBS 形：budget ≪ period）。口径注记（预算授片分派刀
/// 2026-11-19 + arm_slice 收紧刀 2026-11-22·深度优化；补审 2026-11-23 与
/// 2026-11-24 两轮勘正——原「检测延迟已闭合、形态退役、残留仅一条」陈述
/// 过强）：解冻后的再分派走 sched.rs 授片习语（`slice_left =
/// grant_cycles_of()`），授片臂 `arm_after_grant` 在带预算 deadline 且
/// budget<SLICE 时把 CVAL 臂到片终点；授片臂写过 CVAL 才复收紧醒源
/// （`arm_after_grant_rt`）；预算窗内插入别的 tick 时由续跑补臂
/// `arm_budget_reslice` 按剩余预算重臂。
/// 定标读数（`-icount shift=1,sleep=off`，同树两跑逐位同；period=400ms、
/// budget=2ms）：缺省形态再派发段每期实跑 124933 周期，与预算 125000 相差
/// 0.05%（收紧前同探针 2612804——到下个 tick 的间隔，随系统醒源节律变，
/// 该倍数不外推；探针增补验证模式前后两次读数相差 7 周期）。首段不受
/// 收紧作用（本任务以无预算形态派发、派发后才自设预算——首段长度即到
/// 第一个 tick 的间隔，两树同为约 85 万周期）。
/// ok 行各字段：iters=圈数（非 -icount 下随宿主速度变，不作时长依据）、
/// run=累计运行、seg1=首段、segmax=再派发段最大值、stN/vdN=第 N 个
/// stall 拍的时刻与当时本任务 vdeadline（相对首拍）。
/// 读数覆盖面：缺省形态仅本探针形态（单 deadline 任务、无抢占、两次 stall
/// 即收）。两处补臂的端到端读数由验证模式 g1 取（见上方「验证模式两档」
/// 与 task_s5c_inj 注），同树两跑逐位同——再派发段长 84950 对无修复树
/// 6312222，出选自选中段长 125140 到 125377 对 6249867 到 6250103；授片后
/// 复收紧由 g2 取，带内最大唤醒延迟 1138 对无修复树 6250381（逐项数字
/// 与样本量说明见 tools/bench_baseline_icount.notes.md）。
/// 以下不在读数内——①期内被抢占后再派发获整额 budget 重授、被抢前已耗
/// 部分无人记账（switch-out 记账刀）；②预算耗点之前让出时预算终点的臂
/// 被后继任务保留，多一记 tick、后继片长最多延长 budget（另刀）。
/// stall 判读（隙 > period/2）不受影响。
const S5C_BUDGET_MS: u64 = 2;
/// 开跑宽限（PILAT_GRACE_MS 同因：boot 验收对收尾——dl 改档与看门狗
/// 起检都在宽限后）。
const S5C_GRACE_MS: u64 = 1000;
/// 探针总帽（PILAT_CAP_MS 同因：fail loud 帽——帽到链未证由看门狗打
/// FAIL cap 行，不留静默挂跑）。
const S5C_CAP_MS: u64 = 10_000;
/// 确认 stall 数门槛（≥2：第 2 次 stall 检测本身就落在第 2 轮复活后，
/// 即链的两轮实证）。
const S5C_STALLS_NEEDED: u64 = 2;

/// 探针武装位（早读置位 / spawn 块消费）。
static S5C_ARMED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// 探针模式（arm_slice 收紧刀补审 2026-11-24；早读写、spawn 块与 dl 任务体
/// 读；取值 S5C_MODE_DEF/G1/G2）。
static S5C_MODE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
/// g1 确认 stall 门槛：三个被注入的再派发段收齐（缺省形态仍用
/// S5C_STALLS_NEEDED）。
const S5C_G1_STALLS_NEEDED: u64 = 4;
/// g1 注入者截止相对 s5c_dl vdeadline 的偏移（CNTVCT 周期）：i1 取
/// GUARD，i0 取 GUARD − GUARD0，i2 取 GUARD + budget/2。约束 GUARD0 +
/// GUARD + budget/2 = 103500 小于 budget 125000，余量 21500 远大于拍内
/// 处理体时差——D2 拍记账后仍带剩余预算。
const S5C_G1_GUARD: u64 = 1000;
const S5C_G1_GUARD0: u64 = 40_000;
/// g1 尾段收尾帽：vdeadline 变化次数到帽即收（无修复树四次变化约四个
/// 满片，另受时间帽 6 × SLICE 约束）。
const S5C_G1S_CHANGES: u64 = 4;
/// g1 注入者 i1/i2 发布的截止（dl 确认 stall 时读 i1 的 D1；CNTVCT 周期）。
static S5C_G1_D1: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static S5C_G1_D2: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// g1 注入者 i1/i2 的最大唤醒迟延（醒时刻 − 自己的截止；CNTVCT 周期）。
static S5C_G1_THR: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static S5C_G1_LAG2: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// g1 尾段旗（dl 改写自身 vdeadline 后 Release 置位 / 注入者 Acquire 读——
/// 见旗即睡死不再注入）。
static S5C_G1_TAIL: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// g1 共同宽限醒点（CNTVCT 周期；dl 起跑时发布 / 三注入者宽限睡消费——
/// 四任务同拍醒）。
static S5C_G1_GRACE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// g2 每点截止偏移步长与自旋者心跳判窗（CNTVCT 周期）。
const S5C_G2_D_STEP: u64 = 8;
const S5C_G2_HB_PRE: u64 = 1024;
const S5C_G2_HB_POST: u64 = 64;
/// g2 两自旋者的心跳（各自最近一次确知在跑的 CNTVCT；下标 = 任务 arg）。
static S5C_G2_HB: [core::sync::atomic::AtomicU64; 2] = [
    core::sync::atomic::AtomicU64::new(0),
    core::sync::atomic::AtomicU64::new(0),
];
/// dl 任务迭代计数（dl 写 / fair 看门狗读——活性信号；Relaxed 纯计数，
/// stats.rs 纪律）。
static S5C_DL_ITERS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// 收工旗（dl ok 后 Release 置位 / 看门狗 Acquire 读——序发布同 PILAT_END）。
static S5C_DONE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// s5c_dl（spawn 即 PRIO_DEADLINE 入环——DL_ON_RING 账本在 link_back 按
/// 入环时刻位阶计数，在途改档不入账（首版教训见 spawn 块注）；宽限后 klock
/// 窗内补齐预算三件——受害者）：改档窗 = 内核任务直调临界区
/// klock_enter/klock_exit（F 位点先例，task_waker 同款——IRQ 屏蔽先于一切
/// 取锁的次序铁则内置）+ for_each_runnable 找自己（Running 常驻环
/// cur-in-ring、spread=false 恒家核——本核环必含自己；环走查改非链接字段
/// = pi.rs recompute 尾趟先例，遍历契约「只读字段或写 prio_* 等非链接
/// 字段」）。预算三件口径照 syscall.rs apply_sched_attr_to_task 生产写面：
/// 绝对 vdeadline + period→duration_hint_ns + budget→preempt_threshold 且
/// slice_left=budget（prio 双字段已由 spawn_with 落好——此处幂等重写无害；
/// 陷阱：duration_hint_ns 名带 _ns 实存 CNTVCT cycles，vdeadline 同 cycles
/// 口径）。测量环每拍：计数 + 读 CNTVCT 与上拍比隙 + 烧固定小功——隙 >
/// period/2 判一次确认 stall（band 1000 之下无更高者、IRQ 窗短，长隙唯一
/// 来源 = 预算限流）；stall 后循环仍在续跑 = 复活。≥2 次确认 stall 再跑
/// 一段验计数续涨 → 打 ok 行 → 置 DONE → 睡死自净（勿 exit——v1 任务不
/// 退出，task_a/b 注）。g1 验证模式（arm_slice 收紧刀补审 2026-11-24）同体
/// 异环：改档窗与宽限同上，测量环换成带 slice_left 采样、注入者对齐读数
/// 与尾段自选中读数的测量环（函数内模式分派；ok 行照打，另出 S5C-G1 与
/// S5C-G1S 两行）。
extern "C" fn task_s5c_dl(_arg: usize) -> ! {
    use crate::syscall::{NR_CLOCK_READ, NR_THREAD_SLEEP};
    let mut now: u64 = 0;
    // SAFETY: svc 同步异常；now 为本任务私有栈变量（内核高半，copy_out 直拷）。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "s5c_dl: clock_read");
    // g1（arm_slice 收紧刀补审 2026-11-24）：把宽限醒点换算成 CNTVCT 周期
    // 发布给三注入者——它们睡到同一点，四任务同拍醒。注入者若各按起跑时刻
    // 睡，band 0 的 i0 起跑比本任务晚出数个满片，首轮 D0 会落在过去。换算
    // 与 sys_thread_sleep 的 ns_to_vct 同式（先商后余）。缺省形态不进本支。
    if S5C_MODE.load(core::sync::atomic::Ordering::Relaxed) == S5C_MODE_G1 {
        let dl_ns = now + S5C_GRACE_MS * 1_000_000;
        let f = berry_hal_aarch64::timer::cntfrq();
        if f != 0 {
            S5C_G1_GRACE.store(
                (dl_ns / 1_000_000_000) * f + ((dl_ns % 1_000_000_000) * f) / 1_000_000_000,
                core::sync::atomic::Ordering::Relaxed,
            );
        }
    }
    // 宽限睡（绝对锚——pl_low 同法；SVC 语境天然屏蔽窗，睡/续行自动配对）。
    assert_eq!(
        svc4(NR_THREAD_SLEEP as u64, now + S5C_GRACE_MS * 1_000_000, 0, 0),
        0,
        "s5c_dl: 宽限睡眠（boot 验收对收尾）"
    );
    // cycles 口径换算（vdeadline/duration_hint_ns/slice 记账全用 CNTVCT
    // 周期；ms×freq 量级 ≪ u64 无溢出——ns_to_vct 先商后余同因的宽式）。
    let freq = berry_hal_aarch64::timer::cntfrq();
    assert!(freq != 0, "s5c_dl: CNTFRQ 异常");
    let period_vct = S5C_PERIOD_MS * freq / 1000;
    let budget_vct = S5C_BUDGET_MS * freq / 1000;
    // 自我改档窗（窗形态论据见函数头注）。
    let mut armed = false;
    berry_hal_aarch64::kern_lock::klock_enter();
    berry_sched::for_each_runnable(|t| {
        if !armed && t.name == b"s5c_dl".as_slice() {
            armed = true;
            t.prio_base = berry_sched::PRIO_DEADLINE;
            t.prio_effective = berry_sched::PRIO_DEADLINE;
            t.vdeadline = berry_hal_aarch64::timer::cntvct().saturating_add(period_vct);
            t.duration_hint_ns = period_vct;
            let b = budget_vct.min(i32::MAX as u64) as i32;
            t.preempt_threshold = b;
            t.slice_left = b as u64;
        }
    });
    berry_hal_aarch64::kern_lock::klock_exit();
    assert!(armed, "s5c_dl: 改档窗未在本核环上找到自己");
    // 测量环：隙 > period/2 = 确认 stall；帽 = 链迟迟未证时退场（FAIL cap
    // 行由看门狗侧打——dl 只管自己别无限烧 CPU）。
    let half = period_vct / 2;
    let cap_vct = S5C_CAP_MS * freq / 1000;
    let t0 = berry_hal_aarch64::timer::cntvct();
    let mut last = t0;
    let mut stalls: u64 = 0;
    let mut iters: u64 = 0;
    // 时间归一读数（arm_slice 收紧刀补审 2026-11-23）：iters 是圈数，每圈
    // 墙钟成本随宿主负载变（同结构树读数可跨数倍），不作时长依据——另计
    // CNTVCT 口径的运行时长。run = 非 stall 拍的隙之和（累计运行）；
    // cur_seg = 当前运行段累计；seg1 = 首运行段（以无预算形态派发、派发后
    // 才自设预算——结构性不受授片臂收紧作用）；segmax = 其后运行段的最大
    // 值（再派发段——每期实跑时长的直接读数）。stall 拍的隙含被冻时间，
    // 不计入。定标跑法 = `-icount shift=1,sleep=off`（虚拟时钟按指令数
    // 推进，同树两跑逐位同）。
    let mut run: u64 = 0;
    let mut cur_seg: u64 = 0;
    let mut seg1: u64 = 0;
    let mut segmax: u64 = 0;
    // 时间线读数（定标对拍用）：两个 stall 拍相对 t0 的时刻，与那一刻本
    // 任务的 vdeadline 相对 t0 的位置——供 host 侧重建「运行—冻结—复活」
    // 的时序，不靠 iters 反推。
    let mut st_at: [u64; 2] = [0; 2];
    let mut vd_at: [u64; 2] = [0; 2];
    // 模式分派（arm_slice 收紧刀补审 2026-11-24）：缺省形态走原测量环——环体
    // 各行逐字保留（缩进不重排，git diff 可直接核缺省环零改动），指令流与
    // 读数不变；g1 走带采样与注入者对齐读数的测量环（隙判、段账、时间线
    // 采样与缺省环同形，另加 slice_left 采样与 S5C-G1/S5C-G1S 两行）。
    let s5c_mode = S5C_MODE.load(core::sync::atomic::Ordering::Relaxed);
    let ok = match s5c_mode {
        S5C_MODE_G1 => {
            // off = budget/2：i2 截止的偏移，也是「复活拍即 i1 截止拍」的
            // 对齐判窗。rounds = 已收账的再派发段数；al = 其中对齐的段数；
            // segmax2 = 对齐段的段长最大值；slw = 各段 slice_left 最小正值的
            // 最小值；tkmin/tkmax = 各段 slice_left 下降次数的最小/最大值。
            let off_vct = budget_vct / 2;
            let mut g1_rounds: u64 = 0;
            let mut g1_al: u64 = 0;
            let mut segmax2: u64 = 0;
            let mut slw: u64 = budget_vct;
            let mut tkmin: u64 = 0;
            let mut tkmax: u64 = 0;
            // 段内 slice_left 采样累加器（每 16 圈 klock 窗内读自己一次）。
            let mut seg_slw: u64 = u64::MAX;
            let mut seg_prev: u64 = 0;
            let mut seg_tk: u64 = 0;
            let g1_ok = loop {
                for _ in 0..64 {
                    core::hint::spin_loop();
                }
                iters += 1;
                S5C_DL_ITERS.store(iters, core::sync::atomic::Ordering::Relaxed);
                let now2 = berry_hal_aarch64::timer::cntvct();
                let gap = now2.saturating_sub(last);
                if gap > half {
                    stalls += 1;
                    if stalls == 1 {
                        seg1 = cur_seg;
                    } else {
                        if cur_seg > segmax {
                            segmax = cur_seg;
                        }
                        // 再派发段收账：d1 = 本拍时刻 − i1 发布的 D1，落在
                        // [0, off) 即复活拍就是 i1 的截止拍。
                        g1_rounds += 1;
                        if now2.saturating_sub(S5C_G1_D1.load(core::sync::atomic::Ordering::Relaxed))
                            < off_vct
                        {
                            g1_al += 1;
                            if cur_seg > segmax2 {
                                segmax2 = cur_seg;
                            }
                        }
                        let sl_seg = if seg_slw == u64::MAX { budget_vct } else { seg_slw };
                        if sl_seg < slw {
                            slw = sl_seg;
                        }
                        if g1_rounds == 1 || seg_tk < tkmin {
                            tkmin = seg_tk;
                        }
                        if seg_tk > tkmax {
                            tkmax = seg_tk;
                        }
                    }
                    cur_seg = 0;
                    seg_slw = u64::MAX;
                    seg_prev = 0;
                    seg_tk = 0;
                    if stalls <= 2 {
                        st_at[(stalls - 1) as usize] = now2.saturating_sub(t0);
                        vd_at[(stalls - 1) as usize] =
                            s5c_self_read(|t| t.vdeadline).saturating_sub(t0);
                    }
                    if stalls >= S5C_G1_STALLS_NEEDED {
                        break true;
                    }
                } else {
                    run += gap;
                    cur_seg += gap;
                }
                last = now2;
                if iters % 16 == 0 {
                    let sl = s5c_self_read(|t| t.slice_left);
                    if sl > 0 && sl < seg_slw {
                        seg_slw = sl;
                    }
                    if seg_prev != 0 && sl < seg_prev {
                        seg_tk += 1;
                    }
                    seg_prev = sl;
                }
                if now2.saturating_sub(t0) > cap_vct {
                    break false;
                }
            };
            if g1_ok {
                berry_hal_aarch64::kern_lock::with_print_lock(|| {
                    berry_hal_aarch64::uart_puts(b"S5C-G1 rounds=");
                    berry_hal_aarch64::uart_put_dec(g1_rounds);
                    berry_hal_aarch64::uart_puts(b" al=");
                    berry_hal_aarch64::uart_put_dec(g1_al);
                    berry_hal_aarch64::uart_puts(b" segmax2=");
                    berry_hal_aarch64::uart_put_dec(segmax2);
                    berry_hal_aarch64::uart_puts(b" slw=");
                    berry_hal_aarch64::uart_put_dec(slw);
                    berry_hal_aarch64::uart_puts(b" tkmin=");
                    berry_hal_aarch64::uart_put_dec(tkmin);
                    berry_hal_aarch64::uart_puts(b" tkmax=");
                    berry_hal_aarch64::uart_put_dec(tkmax);
                    berry_hal_aarch64::uart_puts(b" thr=");
                    berry_hal_aarch64::uart_put_dec(S5C_G1_THR.load(core::sync::atomic::Ordering::Relaxed));
                    berry_hal_aarch64::uart_puts(b" lag2=");
                    berry_hal_aarch64::uart_put_dec(S5C_G1_LAG2.load(core::sync::atomic::Ordering::Relaxed));
                    berry_hal_aarch64::uart_puts(b"\n");
                });
                // 尾段（出选自选中补臂的读数）：klock 窗内把自己的 vdeadline
                // 改写为 now − 3 个周期（3 × period——replenish 每次 pick 只
                // 推进一个周期，落后三个周期才有连续数轮自选中）并置旗，注入
                // 者醒来见旗即睡死。此后片燃尽拍的 pick 头 lazy_unthrottle 见
                // 周期已到 → 清限流位 → vdeadline += period → 重授预算，出选
                // 仍是自己，走 self_repicked 补臂；每 16 圈读一次自己的
                // vdeadline，相邻两次变化的时刻之差即一轮自选中段长（现行树
                // CVAL = now + budget，约 budget；无修复树停在入口满片，约
                // SLICE）。收尾时机先定：变化次数到帽或距改写超过 6 × SLICE
                // 即收——不依赖 stall 判定（尾段末任务可能停在限流态，无修复
                // 树的追赶段之后空档小于 period/2，stall 检测本就测不出）。
                let now0 = berry_hal_aarch64::timer::cntvct();
                let vd0 = now0.saturating_sub(3 * period_vct);
                assert!(
                    s5c_self_set_vdeadline(vd0),
                    "s5c_dl: 尾段改写窗未在本核环上找到自己"
                );
                S5C_G1_TAIL.store(true, core::sync::atomic::Ordering::Release);
                let mut vd_prev = vd0;
                let mut t_prev = now0;
                let mut n_chg: u64 = 0;
                let mut segmin_s: u64 = 0;
                let mut segmax_s: u64 = 0;
                let tail_cap = 6 * berry_hal_aarch64::timer::slice_cycles();
                loop {
                    for _ in 0..64 {
                        core::hint::spin_loop();
                    }
                    iters += 1;
                    S5C_DL_ITERS.store(iters, core::sync::atomic::Ordering::Relaxed);
                    let now2 = berry_hal_aarch64::timer::cntvct();
                    if iters % 16 == 0 {
                        let vd = s5c_self_read(|t| t.vdeadline);
                        if vd != vd_prev {
                            n_chg += 1;
                            if n_chg >= 2 {
                                let seg = now2.saturating_sub(t_prev);
                                if n_chg == 2 || seg < segmin_s {
                                    segmin_s = seg;
                                }
                                if seg > segmax_s {
                                    segmax_s = seg;
                                }
                            }
                            vd_prev = vd;
                            t_prev = now2;
                        }
                    }
                    if n_chg >= S5C_G1S_CHANGES || now2.saturating_sub(now0) > tail_cap {
                        break;
                    }
                }
                berry_hal_aarch64::kern_lock::with_print_lock(|| {
                    berry_hal_aarch64::uart_puts(b"S5C-G1S n=");
                    berry_hal_aarch64::uart_put_dec(n_chg);
                    berry_hal_aarch64::uart_puts(b" segmin=");
                    berry_hal_aarch64::uart_put_dec(segmin_s);
                    berry_hal_aarch64::uart_puts(b" segmax=");
                    berry_hal_aarch64::uart_put_dec(segmax_s);
                    berry_hal_aarch64::uart_puts(b"\n");
                });
            }
            g1_ok
        }
        _ => loop {
        // 烧固定小功 + 计数（Relaxed 纯计数——看门狗只看涨不看点位）。
        for _ in 0..64 {
            core::hint::spin_loop();
        }
        iters += 1;
        S5C_DL_ITERS.store(iters, core::sync::atomic::Ordering::Relaxed);
        let now2 = berry_hal_aarch64::timer::cntvct();
        let gap = now2.saturating_sub(last);
        if gap > half {
            // 确认 stall：本拍读数只能落在复活后——循环续跑即复活实证。
            stalls += 1;
            // 上一运行段收尾（首段单列，其后各段取最大）。
            if stalls == 1 {
                seg1 = cur_seg;
            } else if cur_seg > segmax {
                segmax = cur_seg;
            }
            cur_seg = 0;
            // 时间线采样（仅前两个 stall 拍）：时刻 + 自读 vdeadline
            //（klock 窗内环走查找自己——与上方改档窗同形，只读）。
            if stalls <= 2 {
                st_at[(stalls - 1) as usize] = now2.saturating_sub(t0);
                let mut vd: u64 = 0;
                berry_hal_aarch64::kern_lock::klock_enter();
                berry_sched::for_each_runnable(|t| {
                    if t.name == b"s5c_dl".as_slice() {
                        vd = t.vdeadline;
                    }
                });
                berry_hal_aarch64::kern_lock::klock_exit();
                vd_at[(stalls - 1) as usize] = vd.saturating_sub(t0);
            }
            if stalls >= S5C_STALLS_NEEDED {
                // 末次 stall 后计数续涨确认（此刻正在跑——再烧一段即证）。
                for _ in 0..1000 {
                    core::hint::spin_loop();
                    iters += 1;
                    S5C_DL_ITERS.store(iters, core::sync::atomic::Ordering::Relaxed);
                }
                break true;
            }
        } else {
            run += gap;
            cur_seg += gap;
        }
        last = now2;
        if now2.saturating_sub(t0) > cap_vct {
            break false;
        }
        },
    };
    if ok {
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"S5C-DLP ok stalls=");
            berry_hal_aarch64::uart_put_dec(stalls);
            berry_hal_aarch64::uart_puts(b" iters=");
            berry_hal_aarch64::uart_put_dec(iters);
            // 时间归一读数（单位 CNTVCT 周期）：budget = 每期预算换算值，
            // 供 host 侧直接对拍 segmax。
            berry_hal_aarch64::uart_puts(b" run=");
            berry_hal_aarch64::uart_put_dec(run);
            berry_hal_aarch64::uart_puts(b" seg1=");
            berry_hal_aarch64::uart_put_dec(seg1);
            berry_hal_aarch64::uart_puts(b" segmax=");
            berry_hal_aarch64::uart_put_dec(segmax);
            berry_hal_aarch64::uart_puts(b" budget=");
            berry_hal_aarch64::uart_put_dec(budget_vct);
            // 时间线（相对 t0）：stN = 第 N 个 stall 拍时刻，vdN = 该拍本任务
            // vdeadline 位置（含饱和减——vdeadline 早于 t0 记 0）。
            for i in 0..2 {
                berry_hal_aarch64::uart_puts(b" st");
                berry_hal_aarch64::uart_put_dec(i as u64 + 1);
                berry_hal_aarch64::uart_puts(b"=");
                berry_hal_aarch64::uart_put_dec(st_at[i]);
                berry_hal_aarch64::uart_puts(b" vd");
                berry_hal_aarch64::uart_put_dec(i as u64 + 1);
                berry_hal_aarch64::uart_puts(b"=");
                berry_hal_aarch64::uart_put_dec(vd_at[i]);
            }
            berry_hal_aarch64::uart_puts(b"\n");
        });
        S5C_DONE.store(true, core::sync::atomic::Ordering::Release);
    }
    // 自净：睡死（勿 exit——v1 任务不退出）；每小时重锚续睡。
    loop {
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "s5c_dl: clock_read 自净");
        assert_eq!(
            svc4(NR_THREAD_SLEEP as u64, now + 3_600_000_000_000, 0, 0),
            0,
            "s5c_dl: 睡死自净"
        );
    }
}

/// s5c_fair（fair prio 0，陪跑 + 看门狗双职）：dl 冻死（附记一缺陷形态——
/// HELD_THROTTLE 后生产面永久不可出选，dl 自己无法自报 FAIL）时本任务
/// 垄断在跑，代行观察：dl 迭代计数静态超 3×period 且收工旗未置 → 打
/// FAIL dl-frozen 行；帽到链未证 → 打 FAIL cap 行。任一收场后睡死自净
///（勿 exit）。3×period 静态判据在固定树上不误报：dl 复活段间隔 ≈
/// period − 片（< 3×period），计数每轮复活都在涨。
extern "C" fn task_s5c_fair(_arg: usize) -> ! {
    use crate::syscall::{NR_CLOCK_READ, NR_THREAD_SLEEP};
    let mut now: u64 = 0;
    // SAFETY: 同 s5c_dl。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "s5c_fair: clock_read");
    // 宽限同睡（dl 在宽限内未起跑——计数静态是设计态非冻死，起检须在
    // 宽限后防误报；PILAT_INF_DELAY_MS 同因防挂死/误报）。
    assert_eq!(
        svc4(NR_THREAD_SLEEP as u64, now + S5C_GRACE_MS * 1_000_000, 0, 0),
        0,
        "s5c_fair: 宽限睡眠"
    );
    let freq = berry_hal_aarch64::timer::cntfrq();
    assert!(freq != 0, "s5c_fair: CNTFRQ 异常");
    let frozen_vct = 3 * S5C_PERIOD_MS * freq / 1000;
    let cap_vct = S5C_CAP_MS * freq / 1000;
    let t0 = berry_hal_aarch64::timer::cntvct();
    let mut last_iters = S5C_DL_ITERS.load(core::sync::atomic::Ordering::Relaxed);
    let mut last_change = t0;
    loop {
        // 降频小忙转（可被 tick 切——dl 复活段 band 1000 恒压本任务）。
        for _ in 0..50_000 {
            core::hint::spin_loop();
        }
        if S5C_DONE.load(core::sync::atomic::Ordering::Acquire) {
            break;
        }
        let n = S5C_DL_ITERS.load(core::sync::atomic::Ordering::Relaxed);
        let now2 = berry_hal_aarch64::timer::cntvct();
        if n != last_iters {
            last_iters = n;
            last_change = now2;
        }
        if now2.saturating_sub(last_change) > frozen_vct {
            // dl 计数静态超 3×period：改档后燃尽即冻死（或从未起跑）——
            // 附记一缺陷形态，代报。
            berry_hal_aarch64::kern_lock::with_print_lock(|| {
                berry_hal_aarch64::uart_puts(b"S5C-DLP FAIL dl-frozen iters=");
                berry_hal_aarch64::uart_put_dec(n);
                berry_hal_aarch64::uart_puts(b"\n");
            });
            break;
        }
        if now2.saturating_sub(t0) > cap_vct {
            // 帽到而链未证（dl 活着但 stall 不足等中间态）——fail loud。
            berry_hal_aarch64::kern_lock::with_print_lock(|| {
                berry_hal_aarch64::uart_puts(b"S5C-DLP FAIL cap iters=");
                berry_hal_aarch64::uart_put_dec(n);
                berry_hal_aarch64::uart_puts(b"\n");
            });
            break;
        }
    }
    // 自净：睡死（勿 exit）；每小时重锚续睡。
    loop {
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "s5c_fair: clock_read 自净");
        assert_eq!(
            svc4(NR_THREAD_SLEEP as u64, now + 3_600_000_000_000, 0, 0),
            0,
            "s5c_fair: 睡死自净"
        );
    }
}

/// klock 窗内只读 s5c_dl 自身的一个字段（arm_slice 收紧刀补审 2026-11-24；
/// 调用方 = s5c_dl 任务体，自己恒在本核环上；回调只读）。
fn s5c_self_read(f: fn(&berry_sched::Task) -> u64) -> u64 {
    let mut v: u64 = 0;
    berry_hal_aarch64::kern_lock::klock_enter();
    berry_sched::for_each_runnable(|t| {
        if t.name == b"s5c_dl".as_slice() {
            v = f(t);
        }
    });
    berry_hal_aarch64::kern_lock::klock_exit();
    v
}

/// klock 窗内改写 s5c_dl 自身的 vdeadline（仅 g1 尾段用——改档窗同形的非
/// 链接字段写）；返回是否在本核环上找到自己。
fn s5c_self_set_vdeadline(vd: u64) -> bool {
    let mut hit = false;
    berry_hal_aarch64::kern_lock::klock_enter();
    berry_sched::for_each_runnable(|t| {
        if !hit && t.name == b"s5c_dl".as_slice() {
            t.vdeadline = vd;
            hit = true;
        }
    });
    berry_hal_aarch64::kern_lock::klock_exit();
    hit
}

/// g1 注入者 s5c_i0/s5c_i1/s5c_i2（arm_slice 收紧刀补审 2026-11-24；arg =
/// 序号 0/1/2；prio 0/8/8）。每轮：klock 窗内经 for_each_runnable 只读
/// s5c_dl 的 vdeadline（记 vd），取各自截止——i0：vd + GUARD − GUARD0、i1：
/// vd + GUARD、i2：vd + GUARD + budget/2；i1/i2 把截止写进各自的 AtomicU64
/// 发布（dl 确认 stall 时读 i1 的 D1）；同窗内直调 block_current(0, 0, D)
/// 纯超时睡（task_sleeper/rwake 同款包络：klock_enter → block → 锁窗内先
/// 读钟 → klock_exit）；醒后记 lat = 醒时刻 − D 的最大值（i1 → S5C_G1_
/// THR、i2 → S5C_G1_LAG2），进下一轮。dl 置 S5C_G1_TAIL 旗后醒来即睡死，
/// 不再注入。宽限睡到 dl 发布的共同醒点 S5C_G1_GRACE（四任务同拍醒）；
/// 醒后见 dl 尚未改档（duration_hint_ns 为 0）则让一个满片再看，见 dl 已
/// 离环则退场。
/// i0 的作用（核实员修正）：deadline 任务经 tick 内直切臂复活，那一拍没有
/// Fair::tick，记账基准停在上一个片尾 tick；预算窗内首拍距那次记账约一个
/// 满片时 delta 远大于预算、当拍限流，两棵树读数相同。i0 的截止比复活拍早
/// GUARD0，到期时它优先级为 0、不高于任何 cur，try_preempt 带门为假不
/// 切，只让本拍的 Fair::tick 照跑一次，把记账基准刷新到 D0 拍。
extern "C" fn task_s5c_inj(arg: usize) -> ! {
    use crate::syscall::{NR_CLOCK_READ, NR_THREAD_SLEEP};
    use berry_sched::WakeReason;
    let mut now: u64 = 0;
    // SAFETY: svc 同步异常；now 为本任务私有栈变量（内核高半，copy_out 直拷）。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "s5c_inj: clock_read");
    // 宽限睡：睡到 s5c_dl 发布的共同宽限醒点（同拍醒，首轮即对齐——见
    // task_s5c_dl 起跑处的 g1 分支）；发布缺位（不应发生）回落各自起跑
    // 时刻 + 宽限的 SVC 睡。
    let grace = S5C_G1_GRACE.load(core::sync::atomic::Ordering::Relaxed);
    if grace != 0 {
        berry_hal_aarch64::kern_lock::klock_enter();
        let _ = berry_sched::block_current(0, 0, grace);
        berry_hal_aarch64::kern_lock::klock_exit();
    } else {
        assert_eq!(
            svc4(NR_THREAD_SLEEP as u64, now + S5C_GRACE_MS * 1_000_000, 0, 0),
            0,
            "s5c_inj: 宽限睡眠"
        );
    }
    let freq = berry_hal_aarch64::timer::cntfrq();
    assert!(freq != 0, "s5c_inj: CNTFRQ 异常");
    let off_vct = S5C_BUDGET_MS * freq / 1000 / 2;
    // (截止相对 vd 的偏移, 发布槽, 最大迟延槽)。
    let (lead, pub_d, max_lat): (
        i64,
        Option<&core::sync::atomic::AtomicU64>,
        Option<&core::sync::atomic::AtomicU64>,
    ) = match arg {
        0 => (S5C_G1_GUARD as i64 - S5C_G1_GUARD0 as i64, None, None),
        1 => (S5C_G1_GUARD as i64, Some(&S5C_G1_D1), Some(&S5C_G1_THR)),
        _ => (
            S5C_G1_GUARD as i64 + off_vct as i64,
            Some(&S5C_G1_D2),
            Some(&S5C_G1_LAG2),
        ),
    };
    while !S5C_G1_TAIL.load(core::sync::atomic::Ordering::Acquire) {
        let mut vd: u64 = 0;
        let mut on_ring = false;
        let mut dl_armed = false;
        berry_hal_aarch64::kern_lock::klock_enter();
        berry_sched::for_each_runnable(|t| {
            if t.name == b"s5c_dl".as_slice() {
                on_ring = true;
                vd = t.vdeadline;
                dl_armed = t.duration_hint_ns != 0;
            }
        });
        if !on_ring {
            // 本核环上没有 s5c_dl（它已收工睡死离环）——不注入，退场睡死。
            berry_hal_aarch64::kern_lock::klock_exit();
            break;
        }
        if !dl_armed {
            // s5c_dl 尚未改档（宽限未满）——让一个满片再看。
            let next = berry_hal_aarch64::timer::cntvct() + berry_hal_aarch64::timer::slice_cycles();
            let _ = berry_sched::block_current(0, 0, next);
            berry_hal_aarch64::kern_lock::klock_exit();
            continue;
        }
        let d = if lead >= 0 {
            vd + lead as u64
        } else {
            vd.saturating_sub(lead.unsigned_abs())
        };
        if let Some(p) = pub_d {
            p.store(d, core::sync::atomic::Ordering::Relaxed);
        }
        let r = berry_sched::block_current(0, 0, d);
        // 顺序例外（rwake 同款）：醒后锁窗内先读钟、后 klock_exit。
        let wake_vct = berry_hal_aarch64::timer::cntvct();
        berry_hal_aarch64::kern_lock::klock_exit();
        if r != WakeReason::Timeout {
            // obj=0 纯睡只能超时自醒——其余醒因 = 睡眠面破损，退场。
            break;
        }
        if let Some(m) = max_lat {
            m.fetch_max(wake_vct.saturating_sub(d), core::sync::atomic::Ordering::Relaxed);
        }
    }
    // 自净：睡死（勿 exit——v1 任务不退出）；每小时重锚续睡。
    loop {
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "s5c_inj: clock_read 自净");
        assert_eq!(
            svc4(NR_THREAD_SLEEP as u64, now + 3_600_000_000_000, 0, 0),
            0,
            "s5c_inj: 睡死自净"
        );
    }
}

/// g2 自旋者 s5c_g2f/s5c_g2g（arm_slice 收紧刀补审 2026-11-24；prio 0；arg =
/// 心跳槽下标 0/1）：宽限睡后纯自旋——保证核不停泊、环上恒有不等于 cur 的
/// 可选者。每圈把 CNTVCT 写进自己的心跳槽 S5C_G2_HB。心跳 = 该自旋者最近
/// 一次确知在跑的时刻：被 tick 切走后心跳停在切走前一圈（只有 IRQ 能切走
/// 正在跑的自旋者，心跳与切走时刻相差不超过一圈），s5c_g2s 醒来据此判
/// 「T 拍确有自旋者被切」——go 臂的直接证据（hit 字段，见 task_s5c_g2s 注）。
extern "C" fn task_s5c_g2_spin(arg: usize) -> ! {
    use crate::syscall::{NR_CLOCK_READ, NR_THREAD_SLEEP};
    let mut now: u64 = 0;
    // SAFETY: svc 同步异常；now 为本任务私有栈变量（内核高半，copy_out 直拷）。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "s5c_g2: clock_read");
    assert_eq!(
        svc4(NR_THREAD_SLEEP as u64, now + S5C_GRACE_MS * 1_000_000, 0, 0),
        0,
        "s5c_g2: 宽限睡眠"
    );
    let hb = &S5C_G2_HB[arg & 1];
    loop {
        let v = berry_hal_aarch64::timer::cntvct();
        hb.store(v, core::sync::atomic::Ordering::Relaxed);
        core::hint::spin_loop();
    }
}

/// 读本核记账基准（Fair::tick 的 last_vct 槽；arm_slice 收紧刀补审
/// 2026-11-24）：只在 klock 窗内调（IRQ 屏蔽——tick 不入，读值稳定）。
fn s5c_last_vct() -> u64 {
    match berry_hal_aarch64::smp::last_vct_slot() {
        // SAFETY: 槽非空即本核 SmpCpu.last_vct 地址（cpu0_init 后恒装）；
        // 只读 volatile，调用点 IRQ 屏蔽。
        Some(p) => unsafe { p.read_volatile() },
        None => 0,
    }
}

/// g2 单点读数（64 点记在栈上，循环后一次打出——见 task_s5c_g2s 注）。
#[derive(Clone, Copy)]
struct S5cG2Pt {
    d: u32,
    lead: u32,
    sw: u32,
    lat: u32,
    hit: u8,
}

/// u64 读数截到 u32（g2 各读数都远小于 u32::MAX，饱和只作防御）。
fn s5c_u32(v: u64) -> u32 {
    v.min(u32::MAX as u64) as u32
}

/// g2 被量者 s5c_g2s（prio 8；arm_slice 收紧刀补审 2026-11-24）：宽限后先
/// 等两自旋者起转（心跳非零），再循环 k = 0..64，每点——
/// a. 读 cval() 记 T，lead = T − cntvct()（干净片尾接近 SLICE；明显偏小 =
///   有背景睡眠者抢在前，该点作废）。
/// b. δ = 8k，截止 D = T + δ。
/// c. klock 窗内读 switches() 记 s0，直调 block_current(0, 0, D) 纯超时睡
///   （task_sleeper 包络）。
/// d. 醒后锁窗内读 now_w = cntvct()、s1 = switches()、本核记账基准
///   last_vct、两自旋者心跳，再 klock_exit；lat = now_w − D，sw = s1 − s0。
/// 时序（两树同）：醒拍 expire 摘出 g2s、try_preempt 直切授片，夹取保住入口
/// rearm，g2s 在跑时 CVAL 即下一片尾 T；block 后自旋者 X 在跑、CVAL 仍是 T。
/// T 拍：入口满片 rearm、expire 不摘（δ 大于入口迟延）、入口收紧把 CVAL 压
/// 到 D、Fair::tick(X) 片燃尽走 go 臂切到 Y——授片臂见现臂 D 不晚于 now，
/// 夹取保 cur 支不命中，CVAL 被写成 now + SLICE（缺口二）；现行树随后复
/// 收紧把 CVAL 写回已过期的 D，eret 后立即重入 tick 摘出 g2s。
/// hit（核实员修正，必须有）：sw = 3 不能单独当「确实走到片燃尽臂」的证据
/// ——角落：block 出选恰好选中醒拍刚被直切切走的任务 C，C 续行时延后的
/// Fair::tick 刷新记账基准，T 拍片不燃尽、不走 go 臂，sw 同为 3 而两树 lat
/// 都小。故 hit 取两项合取：① 本核记账基准不早于 T——T 拍的 Fair::tick 确
/// 在 go 臂判定之前跑过（直切臂先切走的拍里它被延后、基准仍停在 T 之前，
/// 据此排除 tick 内 try_preempt 路径；上界不设——入口到 Fair::tick 读钟
/// 若晚于 D，缺口照样成立）；② 有自旋者心跳落在 [T − S5C_G2_HB_PRE, T +
/// S5C_G2_HB_POST]——该自旋者一直跑到 T 拍才被切走，即被 go 臂切走的 X。
/// 自旋者在被切走后要等下一次派发才续行，切入只能在续行时检测，故这里
/// 读的是心跳而非续行时回填的切入时刻。
/// 行：每点一行 `S5C-G2 k= d= lead= sw= lat= hit=`，64 点循环结束后一次
/// 打出（测量环内不持 PRINT_LOCK——打印窗的 preempt 计数会让落在窗内的
/// tick 跳过 try_preempt 与 go 臂）；收尾一行 `S5C-G2 n= go= band= nbig=
/// latmax=`。带内 = hit 为 1 且 sw 为 3 的点：go = 带内点数，band = 带内 δ
/// 的最小值-最大值（空带打 0-0），nbig = 带内 lat 大于 SLICE/2 的点数，
/// latmax = 带内最大 lat。
extern "C" fn task_s5c_g2s(_arg: usize) -> ! {
    use crate::syscall::{NR_CLOCK_READ, NR_THREAD_SLEEP};
    use berry_sched::WakeReason;
    let mut now: u64 = 0;
    // SAFETY: svc 同步异常；now 为本任务私有栈变量（内核高半，copy_out 直拷）。
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "s5c_g2s: clock_read");
    assert_eq!(
        svc4(NR_THREAD_SLEEP as u64, now + S5C_GRACE_MS * 1_000_000, 0, 0),
        0,
        "s5c_g2s: 宽限睡眠"
    );
    // 等两自旋者起转（它们各按起跑时刻睡宽限，band 0 的起跑晚于本任务；
    // 心跳非零即已在跑）：未起转时让一个满片再看——否则本任务睡下时环上
    // 若无可选者，核停泊，醒来走停泊派发而非直切臂。最多让 64 个满片。
    let mut waits: u32 = 0;
    while (S5C_G2_HB[0].load(core::sync::atomic::Ordering::Relaxed) == 0
        || S5C_G2_HB[1].load(core::sync::atomic::Ordering::Relaxed) == 0)
        && waits < 64
    {
        berry_hal_aarch64::kern_lock::klock_enter();
        let next = berry_hal_aarch64::timer::cntvct() + berry_hal_aarch64::timer::slice_cycles();
        let _ = berry_sched::block_current(0, 0, next);
        berry_hal_aarch64::kern_lock::klock_exit();
        waits += 1;
    }
    let half = berry_hal_aarch64::timer::slice_cycles() / 2;
    let mut pts = [S5cG2Pt { d: 0, lead: 0, sw: 0, lat: 0, hit: 0 }; 64];
    let mut n: usize = 0;
    while n < pts.len() {
        let t = berry_hal_aarch64::timer::cval();
        let lead = t.saturating_sub(berry_hal_aarch64::timer::cntvct());
        let dlt = S5C_G2_D_STEP * n as u64;
        let d = t + dlt;
        berry_hal_aarch64::kern_lock::klock_enter();
        let s0 = berry_sched::switches();
        let r = berry_sched::block_current(0, 0, d);
        // 顺序例外（rwake 同款）：醒后锁窗内先读钟与各读数、后 klock_exit。
        let now_w = berry_hal_aarch64::timer::cntvct();
        let s1 = berry_sched::switches();
        let base = s5c_last_vct();
        let hb0 = S5C_G2_HB[0].load(core::sync::atomic::Ordering::Relaxed);
        let hb1 = S5C_G2_HB[1].load(core::sync::atomic::Ordering::Relaxed);
        berry_hal_aarch64::kern_lock::klock_exit();
        if r != WakeReason::Timeout {
            // obj=0 纯睡只能超时自醒——其余醒因 = 睡眠面破损，带已收点收场。
            break;
        }
        let in_t = |hb: u64| {
            hb >= t.saturating_sub(S5C_G2_HB_PRE) && hb <= t + S5C_G2_HB_POST
        };
        let hit = base >= t && (in_t(hb0) || in_t(hb1));
        pts[n] = S5cG2Pt {
            d: s5c_u32(dlt),
            lead: s5c_u32(lead),
            sw: s5c_u32(s1.saturating_sub(s0)),
            lat: s5c_u32(now_w.saturating_sub(d)),
            hit: if hit { 1 } else { 0 },
        };
        n += 1;
    }
    // 收尾统计（带内 = hit 为 1 且 sw 为 3）。
    let mut go: u64 = 0;
    let mut nbig: u64 = 0;
    let mut bmin: u64 = 0;
    let mut bmax: u64 = 0;
    let mut latmax: u64 = 0;
    for p in &pts[..n] {
        if p.hit == 1 && p.sw == 3 {
            go += 1;
            let (d, lat) = (p.d as u64, p.lat as u64);
            if go == 1 || d < bmin {
                bmin = d;
            }
            if d > bmax {
                bmax = d;
            }
            if lat > half {
                nbig += 1;
            }
            if lat > latmax {
                latmax = lat;
            }
        }
    }
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        for (k, p) in pts[..n].iter().enumerate() {
            berry_hal_aarch64::uart_puts(b"S5C-G2 k=");
            berry_hal_aarch64::uart_put_dec(k as u64);
            berry_hal_aarch64::uart_puts(b" d=");
            berry_hal_aarch64::uart_put_dec(p.d as u64);
            berry_hal_aarch64::uart_puts(b" lead=");
            berry_hal_aarch64::uart_put_dec(p.lead as u64);
            berry_hal_aarch64::uart_puts(b" sw=");
            berry_hal_aarch64::uart_put_dec(p.sw as u64);
            berry_hal_aarch64::uart_puts(b" lat=");
            berry_hal_aarch64::uart_put_dec(p.lat as u64);
            berry_hal_aarch64::uart_puts(b" hit=");
            berry_hal_aarch64::uart_put_dec(p.hit as u64);
            berry_hal_aarch64::uart_puts(b"\n");
        }
        berry_hal_aarch64::uart_puts(b"S5C-G2 n=");
        berry_hal_aarch64::uart_put_dec(n as u64);
        berry_hal_aarch64::uart_puts(b" go=");
        berry_hal_aarch64::uart_put_dec(go);
        berry_hal_aarch64::uart_puts(b" band=");
        berry_hal_aarch64::uart_put_dec(bmin);
        berry_hal_aarch64::uart_puts(b"-");
        berry_hal_aarch64::uart_put_dec(bmax);
        berry_hal_aarch64::uart_puts(b" nbig=");
        berry_hal_aarch64::uart_put_dec(nbig);
        berry_hal_aarch64::uart_puts(b" latmax=");
        berry_hal_aarch64::uart_put_dec(latmax);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    // 自净：睡死（勿 exit——v1 任务不退出）；每小时重锚续睡。
    loop {
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "s5c_g2s: clock_read 自净");
        assert_eq!(
            svc4(NR_THREAD_SLEEP as u64, now + 3_600_000_000_000, 0, 0),
            0,
            "s5c_g2s: 睡死自净"
        );
    }
}

// ---- 方案 B：rwake 真 sleep/wake 唤醒基准（HDR 第二个真实消费者；boot 门控
// spawn 块见上方 dpg::init 后；设计 = docs/调点调度-v1.3.md §9 留刀 +
// docs/调度器设计-v1.2.md §测量基础设施「boot 序列真 sleep/wake」（:403 留刀行））----

/// rwake 的 fw_cfg 具名项名（门控键——手跑/bench 专递
/// `-fw_cfg name=opt/berry/rwake,string=1`；RT_PROBE_NAME 同款「两侧对读
/// 维护」纪律）。独立键、不与 rt 同 boot 混发：两基准同 prio 8 并跑互相
/// 加噪（bench 单通道纪律——bench.py --rt 通道拒绝混跑同因）。
const RWAKE_PROBE_NAME: &str = "opt/berry/rwake";

/// P0-4 生产模式开关的 fw_cfg 具名项名（在位 = 跳过 ktest/bench——手跑/生产专递 `-fw_cfg name=opt/berry/noktest,string=1`；RT/SOAK_PROBE_NAME 同款「两侧对读维护」纪律，极性反转：缺席 = 默认全跑 = smoke 零漂移）。
const NOKTEST_PROBE_NAME: &str = "opt/berry/noktest";

/// EFI 镜像强制测试形态的 fw_cfg 具名项名（在位 = 自检/bench/演示舰队；发布盘默认
/// 生产形态不再依赖任何 fw_cfg 键——Android VM App / 通用 UEFI 机器无需私有键）。
const KTEST_PROBE_NAME: &str = "opt/berry/ktest";

/// 生产形态缺省时间片频率（100Hz = 10ms——与手机产品配方 `sched_slice_hz=100`
/// 同值；100ms 编译期缺省只留给测试/裸核路径）。
const PROD_DEFAULT_SLICE_HZ: u64 = 100;
// Recorded while the rootfs is still a read-only view, before the first task.
static SHELL_IMAGE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// 取指一致性取证开关的 fw_cfg 具名项名（在位 = 关掉用户页的 PoU 指令缓存同步，见 `vmar::icache_sync_page` 与 ktest `test_icache_page`；缺席 = 同步恒在；只在 ktest 靴认——生产靴带了键也照常同步）。
const NOICSYNC_GATE_NAME: &str = "opt/berry/noicsync";

/// 用户缓冲预缺页取证开关的 fw_cfg 具名项名（在位 = ktest 靴里关掉或收窄系统调用入口的预缺页，见 `prefault.rs` 头注；缺席 = 恒在）。
const PREFAULT_GATE_NAME: &str = "opt/berry/noprefault";

/// 卡住看得见面开关的 fw_cfg 具名项名（在位 = 关掉 stuck 面的轮询，`sched::stuck`）。
const NOSTUCK_GATE_NAME: &str = "opt/berry/nostuck";

/// EL0 故障站点取证仪表的 fw_cfg 具名项名（在位 = EL0 致命故障的杀链多打站点行：
/// TTBR0/ASID 对照与 PC/FAR 页表走查，见 `user::fault_site`；缺席 = 杀链零扰动）。
const EXNSITE_PROBE_NAME: &str = "opt/berry/exnsite";

/// K9 看门狗自证探针的 fw_cfg 具名项名（在位 = dpg_press 改跑两样本后停机
/// ——手拼 `-fw_cfg name=opt/berry/wdprobe,string=on`，约两个看门狗时限后整靴
/// fatal, halt 为预期终点；NOKTEST_PROBE_NAME 同款「两侧对读维护」纪律）。不得
/// 与 noktest 同靴：dpg_press 在 noktest 门下不出场，同靴时 dpg::init 打错误行
/// 指路、探针不跑。
const WDPG_PROBE_NAME: &str = "opt/berry/wdprobe";

/// 演示面门的 fw_cfg 具名项名（06 号修窗件 1——idle 满核主根因闭合：
/// task_a/task_b 忙环 + boot EL0 演示舰队〔good/rogue/abuser/spawner/
/// waiter/pinger/ponger〕+ 验收 watchdog 挂此门）。值语义：absent/"on" =
/// 演示面在（现状零漂移；EFI 无键路径天然缺席 = 全演示）；"off"/"clean" =
/// 演示面关（产品/桌面档——runqueue 清空 → tickless park → wfi）。
/// NOKTEST_PROBE_NAME 同款「两侧对读维护」纪律——宿主注入口 = berry CLI
/// fw_cfg 面（display/rtc 同形；justfile `demo=off` 直跑传递）。
const DEMO_FACE_PROBE_NAME: &str = "opt/berry/demo-face";

/// svcmgr 入口 env 旗标位（06 号修窗件 1 后半：spawn_user_env x1 通道——
/// 内核 fw_cfg 门值递 svcmgr 的最小侵入通道。裁决：a) 句柄表新插槽位 =
/// 裸相/rootfs 相槽值漂移（相位序定值 1-9 全占），重排两侧硬编码面 ×100
/// 不可行；b) sysver VMO 扩字段 = fb GOP 相位专属（裸相缺席）+ 编译期常量
/// 页像破「零运行时取数」设计；c) 新 syscall = ABI 号位预算消耗（42/45）
/// 且单 bool 面过重；d) x1 = 落 env gift 语义（spawn 期注入、零新 ABI、
/// 全相位恒在）——采 d。**两侧对读维护**：svcmgr 侧 USER_ENV_DEMO_OFF
/// 同值镜像（RT_PROBE_NAME 同款纪律）。
const USER_ENV_DEMO_OFF: usize = 1 << 0;
/// 生产形旗（开机双模式契约 §9，2026-11-30）：bit 1 = `noktest` 在席——svcmgr
/// 据此不拉 gfxdemo、走查与 app 批生产形跳过或异步分片（设计 arch-v2 §5.4）。
/// **两侧对读维护**：svcmgr 侧同值镜像（USER_ENV_DEMO_OFF 同纪律）。内核侧
/// 真值源 = [`PROD_FORM`]（同一把 `opt/berry/noktest` 键）。
const USER_ENV_PROD_FORM: usize = 1 << 1;
/// GUI 服务关旗（CLI/GUI 分离，2026-12-03）：bit 2 = rootfs 内
/// `etc/boot-params.toml` 第四键 `gui = false` 在位（[`bootparams::gui_off`]）
/// ——帧缓存在席也不拉 GUI 服务。与前两位的真值源不同：不读 fw_cfg（那是
/// QEMU 专属设备，真机没有），读 rootfs 内启动参数——有屏真机「只要命令行」
/// 的通道。**两侧对读维护**：svcmgr 侧同值镜像（USER_ENV_DEMO_OFF 同纪律）。
const USER_ENV_GUI_OFF: usize = 1 << 2;
/// 回读等待门的 fw_cfg 具名项名（调度域遗漏审计 S27 的消费者侧守卫）。在位
/// = svcmgr 在开机批形 `app_launch` 的 intent 回读之前先等子线程 TERMINATED
///（帽在 svcmgr `IT_WAIT_CAP_NS`；SPAWN RPC 形不吃门），「子在读回之前已
/// 退」的时序不再靠宿主停顿撞出来——`sched_getattr` 对已退目标返
/// -EBADSTATE 时 svcmgr 放行（`it --` 观测行）这一支由此有可重复的靴证。
/// 值面不解析——键在即开（sbench 同款）。注入口 = tools/smoke.sh 的 itwait
/// 取证相（`SMOKE_PHASES=itwait` 可单跑，不占端口族）；键表
/// tools/fwcfg-keys.toml 在册。门值经 x1 env 旗标 bit 3 递 svcmgr
///（[`USER_ENV_IT_WAIT`]，两侧对读维护；0/1/2 已分别被 DEMO_OFF / PROD_FORM /
/// GUI_OFF 占用）。缺席 = 现状零漂移（EFI 路无 fw_cfg 具名文件，天然缺席）。
const IT_WAIT_PROBE_NAME: &str = "opt/berry/itwait";
/// svcmgr 入口 env 旗标 bit3 = 回读等待门开（[`IT_WAIT_PROBE_NAME`] 在位；
/// svcmgr 侧 USER_ENV_IT_WAIT 同值镜像）。
const USER_ENV_IT_WAIT: usize = 1 << 3;

/// 读演示面门（[`display_mode_req`] 同款读法：find_file → read_to → trim）。
/// fail-open：缺席/空/超长/读失败/非 "off"|"clean" 值一律 true（现状零漂移
/// ——门键注入错误不静默砍演示面；display 畸形降级 None 同族纪律）。
/// `opt/berry/form`：启动期平台声明——`"<kind>:<w>x<h>:<hz>[:<gpu>[:<power>]]"`，如
/// `phone:1088x1920:120:2:2`。gpu = `GpuTier` 0..4；power = `PowerTier` 0..3（缺省 0 = 市电/未知）。
/// 无键/畸形 → `None`（headless/市电缺省，同现状）。
fn form_from_fwcfg() -> Option<berry_sched::HardwareCaps> {
    use berry_hal_aarch64::fwcfg;
    let e = fwcfg::find_file("opt/berry/form")?;
    if e.size == 0 || e.size > 48 {
        return None;
    }
    let mut buf = [0u8; 48];
    if !fwcfg::read_to(&e, &mut buf[..e.size as usize]) {
        return None;
    }
    parse_form_str(core::str::from_utf8(&buf[..e.size as usize]).ok()?)
}

/// `form_from_fwcfg` 的纯解析半（ktest 钉板）——**已迁 `berry_tierface::HardwareCaps::parse_form_str`**
/// （两架构单源；x86 fw_cfg 读面同用），本函数是薄壳。
pub(crate) fn parse_form_str(s: &str) -> Option<berry_sched::HardwareCaps> {
    berry_sched::HardwareCaps::parse_form_str(s)
}

fn demo_face_on() -> bool {
    use berry_hal_aarch64::fwcfg;
    if berry_hal_aarch64::alt_board() || SHELL_IMAGE.load(core::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    let e = match fwcfg::find_file(DEMO_FACE_PROBE_NAME) {
        Some(e) => e,
        // 键缺席：生产形态默认关（不再让发布镜像默认起演示舰队）；测试形态默认开。
        None => return !prod_form(),
    };
    if e.size == 0 || e.size > 32 {
        return true;
    }
    let mut buf = [0u8; 32];
    if !fwcfg::read_to(&e, &mut buf[..e.size as usize]) {
        return true;
    }
    let s = core::str::from_utf8(&buf[..e.size as usize]).unwrap_or("");
    let s = s.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
    !matches!(s, "off" | "clean")
}

/// rwake 样本轮数（任务书定值 64；间隔 = CNTFRQ/100 ≈ 10ms）。`BENCHRWAKE
/// n=` 收割面与此镜像（n = record_wake_lat 实收非零样本数 ≤ 64——lat==0
/// 被写点静默拒，实测结构上不可达：唤醒路径 IRQ+切换 ≥ 数百周期）。
const RWAKE_ROUNDS: u64 = 64;

/// rwake 任务（方案 B）：64 轮「block_current 纯睡到 deadline → IRQ tick
/// 超时唤醒」的唤醒延迟采样 → `record_wake_lat` 灌 HDR → merged_percentile
/// 出分位。与方案 A（ktest test_hdr_wake 忙等）的差别即本基准的存在理由：
/// 方案 A 量的是「轮询粒度」（醒来是自查 deadline），本任务真睡 SLEEPQ、由
/// on_irq_tick 的 expire_timeouts 摘队唤醒——量到的才是 v1 真实唤醒路径
/// （tick 粒度 + 出选调度）的延迟，HDR wake_lat 路自此有真消费者。
///
/// - **睡点 = `block_current(0, 0, deadline)`**：obj=0/signals=0 = 纯 sleep
///   （wake_matching 对 obj==0 直返 0——纯睡者只能超时自醒，无 signal 面；
///   task_sleeper 路径 1 同款先例）。deadline 直接传 CNTVCT 周期，不走 ns
///   换算（公约 5：换算舍入污染被测量；rt_probe 同纪律）。
/// - 包络（task_sleeper/rt_probe 同款，S-2 E0）：klock_enter → block →
///   **锁窗内先读 wake_vct** → klock_exit（F33/F42 顺序例外：block 返回前
///   舞蹈已重取锁，读点落在重取后且与醒点之间零 tick/切换噪声混入）。
/// - **漏整周期再锚（cyclictest overrun 形——rt_probe 首跑实踩判例）**：
///   间隔 10ms < v1 唤醒粒度（超时扫描只在 tick 跑 = 恒 1 slice = 100ms）
///   ⇒ 每轮 oversleep 几乎必 ≥ δ，纯 `deadline += interval` 绝对递推只会
///   量出漂移阶梯（对调度器的错误指控）——再锚 `醒时刻 + δ` 后每样本恢复
///   「δ 未来请求的唤醒延迟」语义。短档量出的正是定时器粒度本身（p50 ≈
///   1 slice 量级是 v1 的诚实答案；arm-to-deadline 落地后该值应塌缩，本
///   基准即其验收面）。
/// - 断言面 = L0 形状执法（接线执法非数值门禁，test_hdr_wake 同政策）：
///   醒因恒 Timeout / 负延迟 panic（再睡循环破损）/ HDR n ≥ 实录样本数
///   （写点与合并读面不失联）/ p99 ≥ p50（分位单调）。统计数值只出数
///   不设门（公约 2——数值归收割面同表比较）。
extern "C" fn task_bench_rwake(_arg: usize) -> ! {
    use berry_sched::{LatKind, WakeReason};
    // ~10ms（CNTFRQ/100）；不换算 ns——被测量保 CNTVCT 原周期口径。
    let interval = berry_hal_aarch64::timer::cntfrq() / 100;
    let mut deadline = berry_hal_aarch64::timer::cntvct() + interval; // 档首锚
    let mut recorded = 0u64; // 实录非零样本数（HDR n 面的对账基数）
    for _ in 0..RWAKE_ROUNDS {
        berry_hal_aarch64::kern_lock::klock_enter();
        let r = berry_sched::block_current(0, 0, deadline);
        // 顺序例外（rt_probe 行同款）：醒后锁窗内先读 wake_vct、后 klock_exit。
        let wake_vct = berry_hal_aarch64::timer::cntvct();
        berry_hal_aarch64::kern_lock::klock_exit();
        // obj=0 纯睡无 signal 面——非 Timeout = 纯睡语义被破（wake 面破损）。
        assert!(r == WakeReason::Timeout,
                "rwake: 醒因非 Timeout（obj=0 纯睡只能超时自醒——wake 面破损）");
        // oversleep = wake_vct − deadline；负值 = 提前醒 = 再睡循环破损（L0）。
        let lat = match wake_vct.checked_sub(deadline) {
            Some(l) => l,
            None => panic!("rwake: 负唤醒延迟（wake={} < deadline={}）= 再睡循环破损",
                           wake_vct, deadline),
        };
        // record 面值域 1 起（0 静默拒）——显式门 + 本地对账计数。
        if lat > 0 {
            berry_sched::record_wake_lat(lat); // 热路径真 API（本核槽化）
            recorded += 1;
        }
        // 漏整周期再锚（cyclictest overrun 形，取舍实录见任务 doc 注）。
        deadline = if lat >= interval { wake_vct + interval } else { deadline + interval };
    }
    // 分位/总数走 HDR 合并读面（跨核桶位直和；本任务恒 CPU0——place() 内核
    // 任务家核定值，record 已落 CPU0 槽，merged_* 两核和不受损）。
    let n = berry_sched::merged_total(LatKind::Wake);
    let p50 = berry_sched::merged_percentile(LatKind::Wake, 500);
    let p99 = berry_sched::merged_percentile(LatKind::Wake, 990);
    // L0 形状断言：n ≥ 实录（写点→per-CPU 槽→合并读面不失联；ktest 方案 A
    // 收口已清零、boot 期无其他 wake_lat 写者，等值是常态——取 ≥ 容后续
    // 新写者共灌）；p99 ≥ p50（rank 单调 ⇒ 桶上界单调，破坏 = 桶映射 bug）。
    assert!(n >= recorded && n > 0,
            "rwake: HDR 接线断（n={n} < recorded={recorded}——写点与合并读面失联）");
    assert!(p99 >= p50, "rwake: p99={p99} < p50={p50}（分位非单调 = 桶映射 bug）");
    // 单行标记（BENCHRT/BENCHWAKE 族形）：with_print_lock 整行拼完（G43——
    // smp_bringup 后裸打撕行面判例；纯 ASCII + uart 直写，内核任务非 console
    // 通道无分片面）。数值口径 = CNTVCT 周期（换算留收割面）。
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"BENCHRWAKE p50=");
        berry_hal_aarch64::uart_put_dec(p50);
        berry_hal_aarch64::uart_puts(b" p99=");
        berry_hal_aarch64::uart_put_dec(p99);
        berry_hal_aarch64::uart_puts(b" n=");
        berry_hal_aarch64::uart_put_dec(n);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    // 跑完即退（REAPQ 单条流量，rt_probe 同款——非常驻）；标记在 exit 前
    //（其后是死码，Plan B v0.5 gotcha 同族）。
    berry_sched::exit_current()
}

// ---- 回收排水刀（2026-11-24 立、2026-12-04 随 H2 并线落地）：REAPQ churn 探针（boot 门控 spawn
// 块见上方 dpg::init 后 rwake 门旁）----

/// reaplb 的 fw_cfg 具名项名（门控键——注入口 = tools/smoke.sh 的 reaplb 取证相，手跑同传
/// `-fw_cfg name=opt/berry/reaplb,string=1`；RWAKE_PROBE_NAME 同款「两侧
/// 对读维护」纪律，键表 tools/fwcfg-keys.toml 在册）。值面不解析——键在即
/// 全配置。
const REAPLB_PROBE_NAME: &str = "opt/berry/reaplb";

/// 批数（每幕）：每批起一批一上来就退的任务，批间阻塞一个间隔后采样。
const REAPLB_BURSTS: usize = 10;
/// 每批退出任务数（第一幕）。
const REAPLB_PER_BURST: usize = 20;
/// 第二幕每批退出任务数：第一幕的两倍。取 40 与判据 `REAPLB_LEN_LIMIT`（64）有依存，不要调回与第一幕同数的 20。
/// 回收让点若只接在出选 None 臂上，两个忙任务轮转时让点只在偶然出选为 None 的拍才触发、队列按批累积：每批 40 个时两批没排掉（80）就越过判据，这一变异靴三跑都红（a2 读到 80）；每批 20 个时同样两批只有 40、仍在判据之内，同一变异靴曾判过（a2 读到 40；另一跑读到 80 才红——判不判得过看运气），探针对它没有确定的牙。
/// 修后树上采样时刻至多一批在队里，恒在判据之内。
const REAPLB_PER_BURST_ACT2: usize = 40;
/// 批间隔（毫秒；按 CNTFRQ 现算，不走 ns 换算——rwake 同纪律）；收尾段的
/// 空转量同取此值。
const REAPLB_GAP_MS: u64 = 300;
/// 收尾段里等忙任务退出的阻塞步长（毫秒，至多 `REAPLB_EXIT_TRIES` 步）；
/// 随后驱动任务空转占核（见 `task_reaplb` 收尾注）。
const REAPLB_EXIT_MS: u64 = 100;
/// 收尾段等忙任务退出的阻塞步数上限（超限 = 忙任务没退，本幕判不过）。
const REAPLB_EXIT_TRIES: usize = 20;
/// 起忙任务之前等开机验收链收尾的步长与步数上限（50 毫秒 × 400 = 20 秒；链正常
/// 时一两秒内走完，帽只兜链没走完的形——见 [`INTENT_CHAIN_DONE`]）。
const REAPLB_WAIT_MS: u64 = 50;
const REAPLB_WAIT_STEPS: usize = 400;
/// 断言门：采样到的最大队列长度须严格小于此值（取进程帽 64 同数——已退
/// 任务的盒与栈滞留到这个量级时，已退进程的钉住引用同样滞留，spawn 就要
/// 撞帽）。
const REAPLB_LEN_LIMIT: usize = 64;
/// 优先级地堡：忙任务与退出任务 9、驱动任务 10。探针要的形是「常驻忙任务
/// 占核」——三者抬到全体常驻任务（0）与门控探针（8）之上，窗内片的归属
/// 只在忙任务、退出任务与驱动任务之间轮转，不被别的任务插队搅乱；第二幕
/// 的两个等优先级忙任务因此大多数拍的出选拿得到另一个忙任务。高于 9 的
/// 只有瞬态
/// boot bench 对（fa/ai 16/32）。代价 = 窗内（两幕各约 3.7 秒）prio ≤ 8
/// 的任务被压住——所以探针必须自成一次靴（tools/smoke.sh 的 reaplb 取证相）。
const REAPLB_PRIO_HOG: i32 = 9;
const REAPLB_PRIO_DRIVER: i32 = 10;

/// 结束旗标：忙任务看到真才 `exit_current`（每幕起忙任务前清假，收尾时
/// 落真）。原子 static，不入册 writable_globals。
static REAPLB_STOP: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// 在席忙任务数：驱动任务每起一枚加一，忙任务退前减一——收尾段据此等到
/// 本幕忙任务全退。原子 static，不入册 writable_globals。
static REAPLB_HOGS_ALIVE: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// 一幕的读数（判据见 `task_reaplb`）。
struct ReaplbAct {
    /// 批间采样到的最大队列长度。
    max_len: usize,
    /// 收尾后的队列长度（终值）。
    len_end: usize,
    /// 本幕内 REAPQ 溢出计数的增量。
    of_delta: usize,
    /// 本幕内的帧水位峰值。
    pages_peak: usize,
    /// 收尾时本幕忙任务是否全部退出。
    hogs_gone: bool,
}

/// 探针用纯睡：`obj=0/signals=0` 只能超时自醒（rwake 同形），醒因须
/// Timeout——否则是 wake 面破损，L0 断言。
fn reaplb_sleep(gap: u64) {
    use berry_sched::WakeReason;
    berry_hal_aarch64::kern_lock::klock_enter();
    let deadline = berry_hal_aarch64::timer::cntvct() + gap;
    let r = berry_sched::block_current(0, 0, deadline);
    berry_hal_aarch64::kern_lock::klock_exit();
    assert!(
        r == WakeReason::Timeout,
        "reaplb: 纯睡醒因非 Timeout（obj=0 无 signal 面——wake 面破损）"
    );
}

/// 探针用空转占核：开中断忙等满给定时长（CNTVCT 周期域），不取锁不让
/// 出——tick 照常打断，片燃尽照常出选。
fn reaplb_spin_for(dur: u64) {
    let deadline = berry_hal_aarch64::timer::cntvct() + dur;
    while berry_hal_aarch64::timer::cntvct() < deadline {
        core::hint::spin_loop();
    }
}

/// 探针用排水：零锁任务语境直调 `reap_drain`（内核任务直调 yield 的尾同
/// 形）——只须 IRQ 屏蔽，REAPQ 锁与 KL 由 reap_drain 与尾钩子自取自放。
/// `irq_save` 在本 HAL 只读不禁，屏蔽要显式 `disable_irq`；DAIF 存回，
/// 不假设入口解蔽态。
fn reaplb_drain_here() {
    let daif = berry_hal_aarch64::irq_save();
    berry_hal_aarch64::disable_irq();
    berry_sched::reap_drain();
    berry_hal_aarch64::irq_restore(daif);
}

/// 等开机验收链收尾（见 [`INTENT_CHAIN_DONE`]）：每步阻塞纯睡 `step` 周期，至多
/// `cap_steps` 步；返真 = 旗标已置。旗标到帽也没置时照常返回——它只用来让路，不当
/// 门：验收链自己断了会有它的停机行，由冒烟的停机行助手抓，探针照跑照出判决行。
/// 调用方是驱动任务（优先级 10），纯睡期间不占核。
fn wait_intent_chain(step: u64, cap_steps: usize) -> bool {
    let mut n = 0usize;
    while !INTENT_CHAIN_DONE.load(core::sync::atomic::Ordering::Acquire) {
        if n >= cap_steps {
            return false;
        }
        reaplb_sleep(step);
        n += 1;
    }
    true
}

/// 忙任务：开中断空转（任务入口已解蔽——tick 照常打进本核），不 yield、
/// 不 block、不取锁——核上恒有可运行任务，idle 环顶与 yield 尾两个排水点
/// 都到不了；看到结束旗标才退（退前给在席计数减一）。未修树上它独占的
/// 每一片都不排水，REAPQ 按批累积；修后树上片燃尽即被回收让点逼去 idle
/// 转一圈，排水在 idle 环顶做。
extern "C" fn task_reaplb_hog(_arg: usize) -> ! {
    while !REAPLB_STOP.load(core::sync::atomic::Ordering::Relaxed) {
        core::hint::spin_loop();
    }
    REAPLB_HOGS_ALIVE.fetch_sub(1, core::sync::atomic::Ordering::Relaxed);
    berry_sched::exit_current()
}

/// 退出任务：一上来就退（自退出链——每枚给 REAPQ 压一条；内核任务
/// `pinned=0`，退出钩子直通，不碰 HT_DRAINQ）。
extern "C" fn task_reaplb_exit(_arg: usize) -> ! {
    berry_sched::exit_current()
}

/// 跑一幕（两幕同形，只差忙任务数与每批退出任务数）：①起 `hogs` 个忙
/// 任务；②做 10 批派生——每批起 `per_burst` 个一上来就 `exit_current` 的
/// 内核任务，阻塞 300 毫秒，醒后
/// 采一次 `reapq_len(0)` 与帧水位（采样点落在批间阻塞醒来之后）；③落结束
/// 旗标，按 `REAPLB_EXIT_MS` 一步阻塞等忙任务全退（至多
/// `REAPLB_EXIT_TRIES` 步），再空转占核满一个间隔；④读终值 `reapq_len(0)`
/// 与本幕溢出增量。`gap`/`exit_gap` 是 CNTVCT 周期域的两个时长，`of_base`
/// 是本幕开跑前的溢出计数。
fn reaplb_act(
    hogs: usize,
    per_burst: usize,
    gap: u64,
    exit_gap: u64,
    of_base: usize,
) -> ReaplbAct {
    use core::sync::atomic::Ordering::Relaxed;
    REAPLB_STOP.store(false, Relaxed);
    // 起忙任务（运行期 spawn 须 IRQ 屏蔽——ai_bench_round 同款 klock 包络）；
    // 在席计数先加后起（驱动任务优先级最高，忙任务在它阻塞前跑不到）。
    berry_hal_aarch64::kern_lock::klock_enter();
    for _ in 0..hogs {
        REAPLB_HOGS_ALIVE.fetch_add(1, Relaxed);
        berry_sched::spawn_with(task_reaplb_hog, 0, b"reaplb_hog", REAPLB_PRIO_HOG);
    }
    berry_hal_aarch64::kern_lock::klock_exit();

    let mut max_len = 0usize;
    let mut pages_peak = crate::mm::allocated_pages();
    for _ in 0..REAPLB_BURSTS {
        berry_hal_aarch64::kern_lock::klock_enter();
        for _ in 0..per_burst {
            berry_sched::spawn_with(task_reaplb_exit, 0, b"reaplb_exit", REAPLB_PRIO_HOG);
        }
        berry_hal_aarch64::kern_lock::klock_exit();
        reaplb_sleep(gap);
        let len = berry_sched::reapq_len();
        if len > max_len {
            max_len = len;
        }
        let pages = crate::mm::allocated_pages();
        if pages > pages_peak {
            pages_peak = pages;
        }
    }

    // 收尾：落旗标；阻塞等忙任务退出（它们优先级低于驱动任务，驱动不让出
    // 就跑不到；看到旗标即退、退前减在席计数），再空转占核满一个间隔——
    // 此刻驱动任务是最高优先级的独占者，片燃尽拍必落在本段（空转量从醒后
    // 起算整一个间隔：片燃尽拍最迟在授片后一个片长，宿主停顿把醒推晚也
    // 不至于让它落到采样之后），忙任务自退时给自己压的那几条必须在这一段
    // 被排掉。
    REAPLB_STOP.store(true, Relaxed);
    let mut tries = 0usize;
    while REAPLB_HOGS_ALIVE.load(Relaxed) != 0 && tries < REAPLB_EXIT_TRIES {
        reaplb_sleep(exit_gap);
        tries += 1;
    }
    let hogs_gone = REAPLB_HOGS_ALIVE.load(Relaxed) == 0;
    reaplb_spin_for(gap);
    ReaplbAct {
        max_len,
        len_end: berry_sched::reapq_len(),
        of_delta: berry_sched::reapq_overflow_total().saturating_sub(of_base),
        pages_peak,
        hogs_gone,
    }
}

/// 驱动任务（一次性探针，两幕）：开跑前排空存量（boot 相已退任务若还压在
/// REAPQ 里，max 就不只量本探针的增量）。
/// - **第一幕**：一个忙任务占核（不 yield 不 block），驱动任务成批派生一
///   上来就退的内核任务——常驻忙任务下 idle 环顶与 yield 尾都到不了，未修
///   树上 REAPQ 按批累积到 200。
/// - **第二幕**（设计修正的验证）：两个等优先级忙任务靠片燃尽 tick 轮转
///   ——大多数拍的出选拿得到另一个忙任务，驱动任务照第一幕
///   的做法派生（每批 40 个，见 `REAPLB_PER_BURST_ACT2`）与采样。回收让
///   点若只接在「出选 None」臂上，这一幕里让点只在偶然出选为 None 的拍才
///   触发，REAPQ 按批累积、偶尔才排空一次；修正后的判据在出选之前算、
///   不问出选，这一幕的采样时刻至多一批在队里，恒在判据之内（实测读到
///   0）。幕间再排一次存量，让第二幕的读数是它自己的增量。
/// - **判据（每幕各自成立）**：采样到的最大队列长度小于 64、收尾后终值
///   为 0、溢出计数本幕内不涨（串口没有新的 `reapq overflow` 行——告警
///   次数无读口，计数才是判据；该行在 ktest 纪元与运行期各打前四次溢出，之后以
///   计数为准）、
///   忙任务全部退出。两幕都过打
///   `REAPLB ok bursts=10 max=<第一幕最大> max2=<第二幕最大>`；否则打
///   `REAPLB FAIL act=<1 或 2> max=<n> of=<n> len=<n>`（先不过的那一幕的
///   读数，两幕照常跑完）。另有两行非门禁的观察行：水位
///   `REAPLB pages base=<n> peak=<n> final=<n>`（只出数不设门——常驻面的
///   帧噪声在这里没有干净窗，ALLOC 同款取舍）与两幕原始读数
///   `REAPLB acts a1=<max>/<len>/<of> a2=<max>/<len>/<of> hogs=<n>`（先不过
///   的那一幕之外另一幕的读数只在这里——变异靴判读用）。打完即退。
///
/// **并线后的判据面（2026-12-04，随 H2 并进主线）**：主线的 CPU0 另有 tick
/// 入口排水（W3-KL4-b，每拍一排，按锁序前提让位）。单核上本探针钉的是
/// 「常驻忙任务占核时退出回收仍推进」这条性质——tick 入口排水、idle 环顶
/// 排水与片燃尽拍的回收让点三处的合取，不是回收让点一支的独有牙：把回收
/// 让点整支撤掉，单核上 tick 入口排水照常每拍清空队列，本探针照绿（批间隔
/// 远长于一拍，采样恒读到 0）。回收让点自己的牙在副核——副核没有 tick 入口
/// 排水，`REAPSMP` 第一幕的 `park=0`（tools/smoke-smp.sh 相 11）。上面两幕
/// 的「未修树上按批累积」是 2026-11-25 分支上的读数（彼时没有 tick 入口
/// 排水），留作设计依据。
extern "C" fn task_reaplb(_arg: usize) -> ! {
    use core::sync::atomic::Ordering::Relaxed;
    let cntfrq = berry_hal_aarch64::timer::cntfrq();
    let gap = cntfrq * REAPLB_GAP_MS / 1000;
    let exit_gap = cntfrq * REAPLB_EXIT_MS / 1000;

    // 先让开机验收链走完（见 [`INTENT_CHAIN_DONE`]）：忙任务一起来就把它压住，
    // it_probe 的在线断言会在探针窗之后撞上还没走完的链。
    wait_intent_chain(cntfrq * REAPLB_WAIT_MS / 1000, REAPLB_WAIT_STEPS);

    reaplb_drain_here();
    let pages_base = crate::mm::allocated_pages();
    let of_base = berry_sched::reapq_overflow_total();

    // 第一幕：单忙任务。
    let a1 = reaplb_act(1, REAPLB_PER_BURST, gap, exit_gap, of_base);

    // 幕间：排空存量、取第二幕的溢出基线。
    reaplb_drain_here();
    let of_mid = berry_sched::reapq_overflow_total();

    // 第二幕：两个等优先级忙任务靠片燃尽 tick 轮转。
    let a2 = reaplb_act(2, REAPLB_PER_BURST_ACT2, gap, exit_gap, of_mid);
    let pages_end = crate::mm::allocated_pages();
    let pages_peak = if a2.pages_peak > a1.pages_peak {
        a2.pages_peak
    } else {
        a1.pages_peak
    };
    let hogs_alive = REAPLB_HOGS_ALIVE.load(Relaxed);

    let pass1 = a1.max_len < REAPLB_LEN_LIMIT
        && a1.len_end == 0
        && a1.of_delta == 0
        && a1.hogs_gone;
    let pass2 = a2.max_len < REAPLB_LEN_LIMIT
        && a2.len_end == 0
        && a2.of_delta == 0
        && a2.hogs_gone;
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"REAPLB pages base=");
        berry_hal_aarch64::uart_put_dec(pages_base as u64);
        berry_hal_aarch64::uart_puts(b" peak=");
        berry_hal_aarch64::uart_put_dec(pages_peak as u64);
        berry_hal_aarch64::uart_puts(b" final=");
        berry_hal_aarch64::uart_put_dec(pages_end as u64);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    // 两幕原始读数（非门禁）：判决行只带先不过的那一幕，另一幕在这里。
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"REAPLB acts a1=");
        berry_hal_aarch64::uart_put_dec(a1.max_len as u64);
        berry_hal_aarch64::uart_puts(b"/");
        berry_hal_aarch64::uart_put_dec(a1.len_end as u64);
        berry_hal_aarch64::uart_puts(b"/");
        berry_hal_aarch64::uart_put_dec(a1.of_delta as u64);
        berry_hal_aarch64::uart_puts(b" a2=");
        berry_hal_aarch64::uart_put_dec(a2.max_len as u64);
        berry_hal_aarch64::uart_puts(b"/");
        berry_hal_aarch64::uart_put_dec(a2.len_end as u64);
        berry_hal_aarch64::uart_puts(b"/");
        berry_hal_aarch64::uart_put_dec(a2.of_delta as u64);
        berry_hal_aarch64::uart_puts(b" hogs=");
        berry_hal_aarch64::uart_put_dec(hogs_alive as u64);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    // 判决行（BENCHRWAKE 族形：with_print_lock 整行拼完——G43）。
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        if pass1 && pass2 {
            berry_hal_aarch64::uart_puts(b"REAPLB ok bursts=");
            berry_hal_aarch64::uart_put_dec(REAPLB_BURSTS as u64);
            berry_hal_aarch64::uart_puts(b" max=");
            berry_hal_aarch64::uart_put_dec(a1.max_len as u64);
            berry_hal_aarch64::uart_puts(b" max2=");
            berry_hal_aarch64::uart_put_dec(a2.max_len as u64);
        } else {
            let f = if pass1 { &a2 } else { &a1 };
            let act = if pass1 { 2 } else { 1 };
            berry_hal_aarch64::uart_puts(b"REAPLB FAIL act=");
            berry_hal_aarch64::uart_put_dec(act as u64);
            berry_hal_aarch64::uart_puts(b" max=");
            berry_hal_aarch64::uart_put_dec(f.max_len as u64);
            berry_hal_aarch64::uart_puts(b" of=");
            berry_hal_aarch64::uart_put_dec(f.of_delta as u64);
            berry_hal_aarch64::uart_puts(b" len=");
            berry_hal_aarch64::uart_put_dec(f.len_end as u64);
        }
        berry_hal_aarch64::uart_puts(b"\n");
    });
    berry_sched::exit_current()
}

// ---- 回收排水刀评审 S-1：副核回收让点与回环重查的 -smp 2 门控探针 reapsmp（boot 门控武装
// 块见上方 dpg::init 后 REAPLB 门旁；副核挂环点见 secondary_main）----
//
// 被钉的缺陷形：副核上的任务离核之后 park_recheck 直接返回，secondary_main 的 park 环随即无条件武装 wfi——环上刚置 Ready 的让点者，或者本核槽里刚入的条目，随核睡到下一次投向副核的中断（SLEEPQ 最近截止或 SGI）。合格的形态是 park_recheck 回环重查：tick 的回收让点经回环重查位回到环顶重跑排水与出选；任务自己经 block/exit/yield 离核时，派发返回处见本核仍有回收待办（槽非空或句柄排水待办）也回环顶。
// 足迹里只有 park 入口计数能稳定区分「回环重查」与「直接去武装」：CPU1 的 park_cnt 只在 secondary_main 的 park 尾（note_park_cpu）递增；停顿时长则取决于 SLEEPQ 最近截止。
// 探针两幕，判决行由 CPU0 上的驱动任务一次打出。
// 第一幕（回收让点）：忙任务在 CPU1 上把占位盒压进本核槽，下一个片燃尽拍逼出回收让点；判据 = 让点前后 CPU1 park 入口计数之差为 0。
// 第二幕（跨核入槽与跨核踢，评审 S-2；判据形见第二轮评审 S-1、T-1、G-1、G-5）：驱动任务把一批家核为 1 的占位盒从 CPU0 压进 REAPQ。三条判据都与「压队时副核在跑任务还是深 park」无关——条目落进 CPU1 的槽数（槽长度增量加 CPU1 累计排水增量，压队窗内副核排过水也读不小）不少于 8；发往 CPU1 的踢数不少于批数（按目的核的发送计数，只钉发送支）；压队之后两秒帽内 CPU1 把压队后留在槽里的条目排掉（累计排水增量盖过压队后读数）。踢的必要性没有判据：这一靴里副核在跑活性舰队的任务，排水多经片燃尽拍的回收让点完成（量级约一个片长），去踢的变异靴在排水判据上不红——钉它要一枚副核深 park、无别的醒源的静场靴，另记欠账。到达数是全核口径且 GIC 会合并同号 SGI，只打进 ok 行当证据。

/// reapsmp 的 fw_cfg 具名项名（门控键；REAPLB_PROBE_NAME 同款「两侧对读维护」纪律，键表 tools/fwcfg-keys.toml 在册）。值面不解析——键在即全配置。须配 `-smp 2`：单核靴没有副核，忙任务永远不上核，驱动任务等满 8 秒打 `REAPSMP FAIL timeout`。机器断言归 tools/smoke-smp.sh 的副核回收让点相。
const REAPSMP_PROBE_NAME: &str = "opt/berry/reapsmp";

/// 忙任务优先级：高于全体常驻任务与用户进程（0）——CPU1 的环上没有能抢占它或与它争出选的任务；低于门控探针族（8）与 REAPLB 的忙任务和驱动任务（9、10），沿用同一优先级地堡的序。
const REAPSMP_PRIO_BUSY: i32 = 5;
/// 压队前的热身片数（片长取 `slice_cycles`——授片与片记账用的同一单位）：忙任务先在 CPU1 上跑满这么多片，授片、片记账与片燃尽自选中这条 tick 链路走通之后，压队后的下一个片燃尽拍才是被判的那一拍。
const REAPSMP_WARM_SLICES: u64 = 3;
/// 驱动任务的轮询步长（毫秒；按 CNTFRQ 现算，不走 ns 换算——reaplb 同纪律）。
const REAPSMP_POLL_MS: u64 = 100;
/// 驱动任务的轮询步数上限（100 毫秒 × 80 步 = 8 秒）。合格的树上忙任务压队后的下一个片燃尽拍就让点并恢复（名义 100 毫秒，TCG 下约 200 毫秒），热身加让点远在 8 秒之内；带缺陷的树上让点者落回 park 环睡到下一次投向副核的中断——CPU0 起了任务之后是 SLEEPQ 最近截止（驱动任务自己每 100 毫秒的纯睡截止就是最近的那一个）或 SGI，开机窗里 SLEEPQ 尚空时是深 park。恢复不了的等满 8 秒判 FAIL。
const REAPSMP_POLLS: usize = 80;
/// 第二幕之前等开机验收链收尾的步长与步数上限（50 毫秒 × 400 = 20 秒；见
/// [`INTENT_CHAIN_DONE`]）——第二幕的压队窗要在 CPU0 上空转，不压还没走完的链。
const REAPSMP_WAIT_MS: u64 = 50;
const REAPSMP_WAIT_STEPS: usize = 400;
/// 忙任务判完后的长睡时长（秒）：循环睡，不再占 CPU1。
const REAPSMP_SLEEP_S: u64 = 3600;
/// 圈数发布的粒度（圈号低这么多位全零才写原子）。
const REAPSMP_ITER_PUBLISH_SHIFT: u32 = 12;

/// 第二幕一批压入的占位盒数：成批压入让判据对并发噪声不敏感——落槽数与踢数两条读数都是「不少于批数」的下界判据，别处写入只会让它们更大。
const REAPSMP_X_BURST: usize = 16;
/// 第二幕判「条目落进了家核槽」的下限：副核槽占用数增量加 CPU1 累计排水增量不少于它（两段同在一次原子读里，见 `reapsmp_push_batch`）。
const REAPSMP_X_MIN: usize = 8;
/// 第二幕压队前的沉降时长（毫秒）：驱动任务在某一次轮询醒来时见到第一幕判过，此时忙任务已判完入睡（状态 2 落下后几条指令内 Blocked，3600 秒后才醒，见 `task_reapsmp_busy` 尾），先空转这一段再压队。压队窗内副核跑的是舰队的任务还是已 park 由当靴负载定，本靴读数多半是跑任务（排水等它的片燃尽拍），深 park 时靠随行的踢当场醒——两种状态都不影响判据（见 `reapsmp_cross_leg` 头注）。
const REAPSMP_X_SETTLE_MS: u64 = 50;
/// 第二幕等 CPU1 排空的帽（毫秒）：合格的树上副核在跑任务时排空等它的片燃尽拍，量级约一个片长（名义 100 毫秒），深 park 时靠随行的踢当场醒；两秒帽只兜宿主重载下的 TCG 慢。
const REAPSMP_X_DRAIN_MS: u64 = 2000;
/// 门已武装：CPU0 造好盒并落槽之后置真（Release）；副核进 park 环之前 Acquire 读它，真则取指针。原子 static，不入册 writable_globals。
static REAPSMP_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// 忙任务盒指针（`Box::leak` 所出，地址稳定）：副核取走并挂进本核环后本槽清空，所有权归调度器。原子 static，不入册 writable_globals。
static REAPSMP_BUSY: core::sync::atomic::AtomicPtr<berry_sched::Task> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());
/// 第一幕的占位盒指针：忙任务把它压进 REAPQ[1] 的同一步取走（所有权移交回收队列），此后本槽恒空；占位盒由排水释放，入口永不执行。原子 static，不入册 writable_globals。
static REAPSMP_DUMMY: core::sync::atomic::AtomicPtr<berry_sched::Task> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());
/// 第二幕那批占位盒的指针数组（`REAPSMP_X_BURST` 项，各项是家核为 1 的任务盒；数组本体 leaked、地址稳定）：驱动任务压队的同一步取走数组指针（此后本槽恒空），逐项压队后盒的所有权移交回收队列；盒由 CPU1 的排水释放，入口永不执行。原子 static，不入册 writable_globals。
static REAPSMP_XDUMMIES: core::sync::atomic::AtomicPtr<*mut berry_sched::Task> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());
/// 探针状态：0 未开始、1 已压队（等回收让点）、2 已判过、3 超时或前提破。忙任务写 1 与 2（自证失败写 3），驱动任务超时时写 3；写侧 Release、读侧 Acquire——先于状态落下的读数随状态一并可见。
static REAPSMP_STATE: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
/// 忙任务的空转圈数（末次发布值；0 = 从未上核）。
static REAPSMP_ITERS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// 第一幕的判据读数：压队前后 CPU1 park 入口计数之差。0 = 让点后没经过 park 武装、直接被重查出选派发；非 0 = 落回 secondary_main 武装了 wfi。
static REAPSMP_PARK_DELTA: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// REAPQ[1] 长度的末次读数：忙任务轮询到变化时写，驱动任务超时时写它当场的读数；判过时恒 0。
static REAPSMP_LEN1: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
/// 探针用纯睡：`obj=0/signals=0` 只能超时自醒（reaplb_sleep 同形），醒因交调用方裁。klock 包络给出 `block_current` 要求的屏蔽窗；切走与切回由舞蹈按任务的持锁位放锁、重取，续行时仍在屏蔽窗内，出口解蔽。
fn reapsmp_sleep(gap: u64) -> berry_sched::WakeReason {
    let deadline = berry_hal_aarch64::timer::cntvct().wrapping_add(gap);
    berry_hal_aarch64::kern_lock::klock_enter();
    let r = berry_sched::block_current(0, 0, deadline);
    berry_hal_aarch64::kern_lock::klock_exit();
    r
}

/// 圈数发布：空转主循环每圈调一次，圈号低 `REAPSMP_ITER_PUBLISH_SHIFT` 位全零才写原子。
#[inline]
fn reapsmp_publish_iters(iters: u64) {
    if iters & ((1u64 << REAPSMP_ITER_PUBLISH_SHIFT) - 1) == 0 {
        REAPSMP_ITERS.store(iters, core::sync::atomic::Ordering::Relaxed);
    }
}

/// 占位盒入口：按构造永不执行——盒只经 REAPQ[1] 走一遭、由排水释放；万一被派发即自退。
extern "C" fn task_reapsmp_dummy(_arg: usize) -> ! {
    berry_sched::exit_current()
}

/// 忙任务（只在 CPU1 上跑：由 `secondary_main` 挂进本核环，park 环顶第一次 `park_recheck` 派发）。开头自证核号为 1，不是即前提破——状态置 3、自退。此后：
/// - 热身：开中断空转满 `REAPSMP_WARM_SLICES` 个片长（CNTVCT 差值），不 yield、不 block、不取锁——核上恒有可运行任务，本核槽只能靠回收让点逼去 park 环顶排水。
/// - 第一幕：屏蔽窗内取 CPU1 park 入口计数为基线，把占位盒经 `reapq_push_kt` 压进本核 REAPQ[1]（它不是 current、从不在任何栈上运行，排水同步释放），状态置 1，解蔽。下一个片燃尽拍判据 `reap_yield_due_now` 为真，回收让点把本任务置 Ready 并切回 park 环。解蔽后继续空转，每圈读 `reapq_len(1)`：本任务在核上跑的时候本核没有任何排水点在跑，读到 0 即本任务已被切离过核。再取一次 park 计数，差值写 `REAPSMP_PARK_DELTA`。
/// 判据只看 park 计数差、不看时长：带缺陷的停顿长度取决于 SLEEPQ 最近截止，有短睡者时被压得很短，时长判不出来；park 入口计数是该缺陷的直接足迹（CPU1 的 park_cnt 只在 secondary_main 的 park 尾递增）。
/// 驱动任务超时（状态 3）时不再等。判完或放弃后循环长睡，不再占 CPU1。全程不打印（UART 单写者）、不断言——判决行由 CPU0 一侧的 `task_reapsmp_driver` 打。
extern "C" fn task_reapsmp_busy(_arg: usize) -> ! {
    use berry_hal_aarch64::smp::sw_park_readout;
    use core::sync::atomic::Ordering::{Acquire, AcqRel, Relaxed, Release};
    if berry_hal_aarch64::smp::cpu_id() != 1 {
        REAPSMP_STATE.store(3, Release);
        berry_sched::exit_current();
    }
    // 热身：跑满若干片长，让 tick 链路先走通。
    let warm_end = berry_hal_aarch64::timer::cntvct()
        .wrapping_add(berry_hal_aarch64::timer::slice_cycles().saturating_mul(REAPSMP_WARM_SLICES));
    let mut iters: u64 = 0;
    while berry_hal_aarch64::timer::cntvct() < warm_end {
        iters = iters.wrapping_add(1);
        reapsmp_publish_iters(iters);
        core::hint::spin_loop();
    }
    // 第一幕——压队：屏蔽窗内取基线、压占位盒、落状态——解蔽后的下一个片燃尽拍即被判的那一拍。
    berry_hal_aarch64::disable_irq();
    let park_before = sw_park_readout().3;
    let dummy = REAPSMP_DUMMY.swap(core::ptr::null_mut(), AcqRel);
    let mut pushed = !dummy.is_null();
    if pushed {
        // SAFETY: 本核 IRQ 屏蔽窗内；占位盒是 CPU0 以 Box::leak 所出的任务盒，地址稳定、不在任何环或队列上、从不在栈上运行，唯一别名刚被 swap 取走——压队后不再触它。
        let out = unsafe { berry_sched::reapq_push_kt(dummy) };
        // 回执须为入队（本核槽此刻恒空）；溢出即前提破——按没压上处置，状态落 3 交驱动任务判超时。
        pushed = matches!(out, berry_sched::ReapPut::Push { .. });
    }
    REAPSMP_STATE.store(if pushed { 1 } else { 3 }, Release);
    berry_hal_aarch64::enable_irq();
    // 判：等本核槽排空（读到 0 时本任务已经让点过并恢复运行）；驱动任务叫停即放弃。
    let mut last_len = usize::MAX;
    let mut resumed = false;
    if pushed {
        loop {
            iters = iters.wrapping_add(1);
            reapsmp_publish_iters(iters);
            let len = berry_sched::reapq_len_cpu(1);
            if len != last_len {
                REAPSMP_LEN1.store(len, Relaxed);
                last_len = len;
            }
            if len == 0 {
                // 驱动任务已判超时则不改判（状态 3 留给它的判决行）。
                resumed = REAPSMP_STATE.load(Acquire) != 3;
                break;
            }
            if REAPSMP_STATE.load(Acquire) == 3 {
                break;
            }
            core::hint::spin_loop();
        }
    }
    if resumed {
        // 屏蔽窗包住读数与状态：二者之间不夹进让点。
        berry_hal_aarch64::disable_irq();
        let park_delta = sw_park_readout().3.wrapping_sub(park_before);
        REAPSMP_PARK_DELTA.store(park_delta, Relaxed);
        REAPSMP_LEN1.store(0, Relaxed);
        REAPSMP_STATE.store(2, Release);
        berry_hal_aarch64::enable_irq();
    }
    // 长睡：醒一次睡一次，醒因不验（纯睡面无 signal 对象）。
    let gap = berry_hal_aarch64::timer::cntfrq().saturating_mul(REAPSMP_SLEEP_S);
    loop {
        reapsmp_sleep(gap);
    }
}

/// 第二幕（跨核入槽与跨核踢）的读数。
struct ReapsmpCross {
    /// 这一批落进副核槽的枚数下界：副核槽占用数增量加副核累计排水增量（两个读数各出自一次原子读，见 `reapsmp_push_batch`）。合格 = 至少 `REAPSMP_X_MIN`。
    landed: usize,
    /// 压队窗内发往 CPU1 的踢数（按目的核的发送计数前后之差）。合格 = 至少 `REAPSMP_X_BURST`。
    kicks: usize,
    /// 压队之后（同一屏蔽窗内）CPU0 槽的长度：只作证据（条目没按家核入槽时整批留在本核槽，这个数才大），不是判据。
    own: usize,
    /// 从压队到副核把压队后留在槽里的条目排完的微秒数（没排完 = 到帽时的读数）。
    us: u64,
    /// 压队后留在副核槽里的条目是否在帽内排完。
    drained: bool,
    /// 压队之后这一窗内 SGI_RESCHEDULE 的到达数（全核到达口径）：只作证据，不作判据——GIC 合并同号 SGI，窗内别处入队的 SGI 也计入。
    sgi: u32,
}

/// 空转满 `ms` 毫秒（CNTVCT 差值；`freq` 是 CNTFRQ）。
fn reapsmp_spin_ms(freq: u64, ms: u64) {
    let end = berry_hal_aarch64::timer::cntvct().wrapping_add(freq / 1000 * ms);
    while berry_hal_aarch64::timer::cntvct() < end {
        core::hint::spin_loop();
    }
}

/// 第二幕一批压队的读数（全部在本核屏蔽窗内读得）。
struct ReapsmpBatch {
    /// 落进副核槽的枚数下界。
    landed: usize,
    /// 发往 CPU1 的踢数。
    kicks: usize,
    /// 压队之后副核槽的长度。
    after: usize,
    /// 压队之后副核的累计排水数（排水判据的基数）。
    reaped: usize,
    /// 压队之后本核槽的长度（证据面）。
    own: usize,
    /// 计时起点（解蔽之前取；排水耗时从压队完成起算）。
    t0: u64,
}

/// 第二幕的一批压队（屏蔽窗内）——两个读数各自是一次原子读。副核槽的占用数只增于压队、只减于副核自己的排水，副核的排水在同一次读改写里给累计排水加上它排掉的枚数，所以「占用数 + 累计排水」只增于落槽；占用数与累计排水同在一个原子字里（`reapq_len_reaped`），压队前后两个读数的两段增量之和就是这一批落进副核槽的枚数，副核在压队窗内排过水也读不小，不依赖两读之间的次序。踢数是本核对同一原子变量的先后两读，读数精确。计时起点取在解蔽之前。
fn reapsmp_push_batch(xs: &[*mut berry_sched::Task]) -> ReapsmpBatch {
    berry_hal_aarch64::disable_irq();
    let (before, reaped0) = berry_sched::reapq_len_reaped_cpu(1);
    let kicks0 = berry_sched::reapq_kicks(1);
    for &x in xs {
        // SAFETY: 本核 IRQ 屏蔽窗内；`x` 是 boot 屏蔽窗里以 Box::leak 所出的任务盒，地址稳定、不在任何环或队列上、从不在栈上运行，别无别名——压队后不再触它。条目的家核是 1：它落 CPU1 的槽、由 CPU1 的排水释放。回执不在这里判——溢出会让落槽数读小，判决行的 xlen 一支兜住。
        let _ = unsafe { berry_sched::reapq_push_kt(x) };
    }
    let (after, reaped1) = berry_sched::reapq_len_reaped_cpu(1);
    let kicks1 = berry_sched::reapq_kicks(1);
    let own = berry_sched::reapq_len();
    let t0 = berry_hal_aarch64::timer::cntvct();
    berry_hal_aarch64::enable_irq();
    ReapsmpBatch {
        landed: after.saturating_sub(before) + reaped1.saturating_sub(reaped0),
        kicks: kicks1.saturating_sub(kicks0),
        after,
        reaped: reaped1,
        own,
        t0,
    }
}

/// 第二幕（驱动任务在 CPU0 上跑）：先空转 `REAPSMP_X_SETTLE_MS` 沉降，再压一批并读落槽数与踢数；之后空转轮询副核槽的读数，直到压队后留在槽里的条目排完（累计排水自压队后读数起的不小于压队后读数的占用数——占用数与累计排水数出自同一次原子读，其后完成的排水都排过这批条目）或到 `REAPSMP_X_DRAIN_MS` 帽。全程不睡、不持锁（压队口自取 REAPQ 锁）、不打印。
/// 压队时副核在跑任务还是深 park 都不影响判据：在跑任务时随行的踢被服务掉但对副核零调度效果，排水等它的片燃尽拍（现行靴形，量级约一个片长）；深 park 时第一发踢就叫醒它排水，可能排在本批压完之前——落槽数把排水增量算进去，读数不因此变小。
fn reapsmp_cross_leg() -> ReapsmpCross {
    use core::sync::atomic::Ordering::AcqRel;
    let freq = berry_hal_aarch64::timer::cntfrq();
    reapsmp_spin_ms(freq, REAPSMP_X_SETTLE_MS);
    let sgi0 = berry_hal_aarch64::wake::sgi_resched_arrivals();
    let xs = REAPSMP_XDUMMIES.swap(core::ptr::null_mut(), AcqRel);
    let batch = if !xs.is_null() {
        // SAFETY: 数组本体是 boot 屏蔽窗里 Box::leak 所出、长度恰为 REAPSMP_X_BURST（同批写入，此后只读），地址稳定；本核 IRQ 屏蔽窗外只读切片。
        let xs = unsafe { core::slice::from_raw_parts(xs, REAPSMP_X_BURST) };
        Some(reapsmp_push_batch(xs))
    } else {
        None
    };
    let mut drained = false;
    let mut t_end = berry_hal_aarch64::timer::cntvct();
    if let Some(b) = &batch {
        let cap = freq / 1000 * REAPSMP_X_DRAIN_MS;
        while berry_hal_aarch64::timer::cntvct().wrapping_sub(b.t0) < cap {
            t_end = berry_hal_aarch64::timer::cntvct();
            if berry_sched::reapq_len_reaped_cpu(1).1.saturating_sub(b.reaped) >= b.after {
                drained = true;
                break;
            }
            core::hint::spin_loop();
        }
    }
    let us = batch.as_ref().map_or(0, |b| t_end.wrapping_sub(b.t0) / (freq / 1_000_000).max(1));
    // 排空之后再等一小段才读到达计数：收端中断里的加法可能晚于排水对本核可见。
    reapsmp_spin_ms(freq, 10);
    match batch {
        Some(b) => ReapsmpCross { landed: b.landed, kicks: b.kicks, own: b.own, us, drained, sgi: berry_hal_aarch64::wake::sgi_resched_arrivals().wrapping_sub(sgi0) },
        None => ReapsmpCross { landed: 0, kicks: 0, own: 0, us: 0, drained: false, sgi: 0 },
    }
}

/// 驱动任务（CPU0）：每 `REAPSMP_POLL_MS` 纯睡一步看 `REAPSMP_STATE`，等到 2 或 3，或等满 `REAPSMP_POLLS` 步；第一幕判过（状态 2 且 park 计数差为 0）才走第二幕 `reapsmp_cross_leg`；然后打判决行（纯 ASCII，with_print_lock 整行拼完），打完即退。
/// - 全过：`REAPSMP ok park=<差值> iters=<圈数> xlen=<落槽数> xkick=<踢数> xus=<微秒> xsgi=<到达数>`——`park` 是忙任务记下的 CPU1 park 入口计数差（合格为 0），`xlen` 是这一批落进 CPU1 槽的枚数下界（至少 8），`xkick` 是压队窗内发往 CPU1 的踢数（至少 16），`xus` 是压队到副核排完压队后留在槽里的条目的微秒数，`xsgi` 只作证据。
/// - 第一幕：状态 2 而差值非 0 打 `REAPSMP FAIL park=<差值> iters=<圈数> (park armed after yield)`——让点经过了 park 武装。等满或状态 3 时把状态置 3（叫停忙任务）并打 `REAPSMP FAIL timeout iters=<圈数> len1=<reapq_len(1)> (no reap yield or no resume)`——回收让点没发生或没恢复；`iters=0` 是忙任务从未上核（单核靴，或副核没读到门），`len1` 非 0 是压队后本核槽没人排，`len1` 为 0 而状态没到 2 是排水已做、忙任务没恢复运行。
/// - 第二幕：落进 CPU1 槽的枚数下界不到 8 打 `REAPSMP FAIL xlen=<落槽数> own=<CPU0 槽长> xkick=<踢数> (cross-core entries not in home slot after push)`——条目没按家核入槽（`own` 大即整批留在本核槽，踢数也随之是 0）；落槽数够而压队窗内发往 CPU1 的踢数不到批数打 `REAPSMP FAIL xkick=<踢数> xlen=<落槽数> (cross-core push did not kick the home core)`——跨核压队没踢家核；帽内副核没把压队后留在槽里的条目排完打 `REAPSMP FAIL xdrain len1=<当场值> xus=<微秒> xkick=<踢数> xsgi=<到达数> (home core did not drain the cross-core entries)`——家核没排到这批条目。
/// 第一幕的判据见 `task_reapsmp_busy`（只看 park 计数差，不看时长）。
extern "C" fn task_reapsmp_driver(_arg: usize) -> ! {
    use berry_sched::WakeReason;
    use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};
    let freq = berry_hal_aarch64::timer::cntfrq();
    let period = freq * REAPSMP_POLL_MS / 1000;
    let mut state = REAPSMP_STATE.load(Acquire);
    let mut polls = 0usize;
    while state < 2 && polls < REAPSMP_POLLS {
        polls += 1;
        let r = reapsmp_sleep(period);
        assert!(
            r == WakeReason::Timeout,
            "reapsmp: 驱动任务纯睡醒因非 Timeout（obj=0 无 signal 面——wake 面破损）"
        );
        state = REAPSMP_STATE.load(Acquire);
    }
    let iters = REAPSMP_ITERS.load(Relaxed);
    let park_delta = REAPSMP_PARK_DELTA.load(Relaxed);
    let len1 = if state == 2 {
        REAPSMP_LEN1.load(Relaxed)
    } else {
        // 叫停忙任务；超时读数取当场值。
        REAPSMP_STATE.store(3, Release);
        let now = berry_sched::reapq_len_cpu(1);
        REAPSMP_LEN1.store(now, Relaxed);
        now
    };
    // 第二幕只在第一幕判过后走（第一幕不过时判决行只报第一幕）。
    let legs_ok = state == 2 && park_delta == 0;
    if legs_ok {
        // 先让开机验收链走完（见 [`INTENT_CHAIN_DONE`]）：第二幕的沉降与排水轮询
        // 要在 CPU0 上空转；第一幕的轮询是阻塞睡，不压它。
        wait_intent_chain(freq * REAPSMP_WAIT_MS / 1000, REAPSMP_WAIT_STEPS);
    }
    let cross = if legs_ok {
        reapsmp_cross_leg()
    } else {
        ReapsmpCross { landed: 0, kicks: 0, own: 0, us: 0, drained: false, sgi: 0 }
    };
    // 判决行（BENCHRWAKE 族形：with_print_lock 整行拼完——G43）。
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        use berry_hal_aarch64::{uart_put_dec, uart_puts};
        if state != 2 {
            uart_puts(b"REAPSMP FAIL timeout iters=");
            uart_put_dec(iters);
            uart_puts(b" len1=");
            uart_put_dec(len1 as u64);
            uart_puts(b" (no reap yield or no resume)\n");
            return;
        }
        if park_delta != 0 {
            uart_puts(b"REAPSMP FAIL park=");
            uart_put_dec(park_delta);
            uart_puts(b" iters=");
            uart_put_dec(iters);
            uart_puts(b" (park armed after yield)\n");
            return;
        }
        if cross.landed < REAPSMP_X_MIN {
            uart_puts(b"REAPSMP FAIL xlen=");
            uart_put_dec(cross.landed as u64);
            uart_puts(b" own=");
            uart_put_dec(cross.own as u64);
            uart_puts(b" xkick=");
            uart_put_dec(cross.kicks as u64);
            uart_puts(b" (cross-core entries not in home slot after push)\n");
            return;
        }
        if cross.kicks < REAPSMP_X_BURST {
            uart_puts(b"REAPSMP FAIL xkick=");
            uart_put_dec(cross.kicks as u64);
            uart_puts(b" xlen=");
            uart_put_dec(cross.landed as u64);
            uart_puts(b" (cross-core push did not kick the home core)\n");
            return;
        }
        if !cross.drained {
            uart_puts(b"REAPSMP FAIL xdrain len1=");
            uart_put_dec(berry_sched::reapq_len_cpu(1) as u64);
            uart_puts(b" xus=");
            uart_put_dec(cross.us);
            uart_puts(b" xkick=");
            uart_put_dec(cross.kicks as u64);
            uart_puts(b" xsgi=");
            uart_put_dec(cross.sgi as u64);
            uart_puts(b" (home core did not drain the cross-core entries)\n");
            return;
        }
        uart_puts(b"REAPSMP ok park=");
        uart_put_dec(park_delta);
        uart_puts(b" iters=");
        uart_put_dec(iters);
        uart_puts(b" xlen=");
        uart_put_dec(cross.landed as u64);
        uart_puts(b" xkick=");
        uart_put_dec(cross.kicks as u64);
        uart_puts(b" xus=");
        uart_put_dec(cross.us);
        uart_puts(b" xsgi=");
        uart_put_dec(cross.sgi as u64);
        uart_puts(b"\n");
    });
    berry_sched::exit_current()
}


// ---- G3-4：bench-lat IPC 路（草案 §4 wake→run 段补盲；boot 门控 spawn 块
// 见 main 尾段；设计 = docs/G3全抢占实施设计草案-v1.0.md §4 + 基准与压力测试
// 设计.md R 线家族）----

/// bench-lat 的 fw_cfg 具名项名（门控键——bench.py --lat 专递
/// `-fw_cfg name=opt/berry/lat,string=1`；RT_PROBE_NAME 同款「两侧对读
/// 维护」纪律）。
const LAT_PROBE_NAME: &str = "opt/berry/lat";

/// bench-lat 每路样本数（草案 §4 直方图复用 R-0/R-1 家族口径；与 bench.py
/// BENCHLAT_RE 的 n=32 字面镜像——改样本数须同步分位秩与收割面）。
const LAT_SAMPLES: usize = 32;
// 分位秩与 LAT_SAMPLES 钉板耦合（rt_probe 同款编译期拦静默漂移）：
// p50 = ceil(50·32/100) = 16 → s[15]、p90 = ceil(90·32/100) = 29 → s[28]、
// p99 = ceil(99·32/100) = 32 → s[31]（== max，最近秩的诚实结果）。
const _: () = {
    assert!(LAT_SAMPLES == 32, "LAT_SAMPLES 变更须同步分位秩与 bench.py 镜像");
};

/// G3-5 候选① C 形（常驻再触发，evidence-g3-5recon.md 后继刀形 1）：
/// 两路 lat 触发 Event 的 ObjRef 地址（soak∧lat 双门在位时 soakmon 门块
/// 创建置入——soak-g3.sh 三键齐发形态；0 = 未装）。bench.py --lat 单门
/// （无 soakmon）= 两路保持一次性原形：waker/sleeper boot 周期毕读静态
/// 得 0 → exit_current 退场（bench.py --lat 收割面零改动）。
/// 信号面：task_soakmon 每拍行后在锁窗内 signal(LAT_TRIG_BIT) +
/// wake_matching；位清理由被唤醒 waker 自做（每事件恰一等待者——共享
/// 清位竞速结构性不发生）。漏拍自愈：signal 置位先于 wake_matching，
/// waker 周期竞速中未在等 = 位锁存，下轮 poll-first 即醒（追拍不丢；
/// 连续多拍并至只并成一次周期 = 收割行数短于拍数——宿主恰 N+1 行断言
/// 抓形破）。〔f4 F1 修实装 2026-11-05：两睡点睡前锁窗内补位 poll——
/// 原裸 block_current 不查位 = 本注宣称语义虚构，已修。〕
static LAT_TRIG_IPC_OBJ: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
static LAT_TRIG_SGI_OBJ: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
/// 触发位（LAT 家族位段 1<<48/49 顺延；内核内部位——Event 对象落内核
/// 私有表，不过 ABI object_signal 面；(obj,bit) 匹配键因对象隔离不撞）。
const LAT_TRIG_BIT: u64 = 1 << 50;
/// 触发等待远界（秒）：**首拍网格 t0+5×period=300s**（soakmon 有意留 5
/// 拍前置让基线落稳态）——boot 周期末重睡点到首触发 gap 恒 <300s（重睡点
/// X>0 ⟹ gap<300），稳态拍距 60s+jitter；480 = 300 + 60% 裕量。首验红案
/// （2026-11-05 验形跑）：180s「3 拍裕量」误按稳态拍距算——首拍前 180s
/// 界先到期 → 两路 sleeper 双 Timeout panic。连漏 8 拍 = Timeout 醒因断言
/// 红（fail-loud，不挂死）。同值喂 IPC 路 sleeper 握手 far（周期间隔同
/// 拍距）与 EL0 latslp 模板 δ（480e9 ns）。
const LAT_TRIG_FAR_S: u64 = 480;

/// lat sleeper（G3-4 IPC 路；G3-5 候选① C 形常驻化）：批环「32 轮睡
/// 唤醒 → run 侧测 wake→run 段 → 批毕打 BENCHLAT 行 → 回睡等下周期」。
///
/// - 睡点直调 `block_current`（rt_probe 同款：SVC 面折算被绕过，deadline
///   本来就是 CNTVCT 周期；**不走 ns 换算**——公约 5）。deadline = 480s
///   远界（C 形：首触发在 soakmon 首拍网格 t0+300s，稳态 60s 拍距——远界
///   口径见 LAT_TRIG_FAR_S 注；漏醒兜底 = Timeout 醒因断言 fail-loud，
///   不挂死）。
/// - **run 侧读点**（本路的被测量）：醒后续行锁窗内先取 `wake_stamp_take`
///   （= note_wake 戳）再读 now（rt_probe wake_vct 读序同款——读点与醒点
///   之间零 tick/切换噪声混入）；样本 = now − 戳，`checked_sub` 负值 panic
///   （L0 严格执法，R-0 on_wake 负延迟同族）。
/// - 醒因恒须 Signaled（waker 侧 wake_matching 按位唤醒；Timeout = 漏醒
///   = 握手面破损）；戳缺位（0）= note_wake 戳面破损——双双 L0 断言。
/// - 批尾：全排序 → 单行 `BENCHLAT,lane=ipc,n=,min=,p50=,p90=,p99=,max=`
///   （BENCHRT 六字段族形，G43 拼行）+ 完成标记 `LATIPC ok n=32`
///   （bench.py --lat 通道 DONE 面，`RT ok` 同形）。
/// - **C 形常驻再触发**（evidence-g3-5recon.md 后继刀形 1，2026-11-05）：
///   批毕读 `LAT_TRIG_IPC_OBJ`——非 0（soak∧lat 双门）= 回睡续批（下周期
///   由 soakmon 拍后触发 waker 再发起，批界即周期界恰一唤醒一样本）；
///   0（bench --lat 单门）= 原一次性形逐字保留（boot 周期照跑，采样毕
///   exit_current 退场——bench.py --lat 收割面零改动）。
extern "C" fn task_lat_slp(arg: usize) -> ! {
    use berry_sched::WakeReason;
    // 480s 远界（LAT_TRIG_FAR_S 注——首拍网格 300s 后才首触发，180s 会
    // 先到期；boot 周期毫秒-秒级轮转不贴界）。
    let far = LAT_TRIG_FAR_S * berry_hal_aarch64::timer::cntfrq();
    let mut samples = [0u64; LAT_SAMPLES];
    loop {
        for slot in samples.iter_mut() {
            berry_hal_aarch64::kern_lock::klock_enter();
            let r = berry_sched::block_current(
                arg, LAT_EV_BIT,
                berry_hal_aarch64::timer::cntvct() + far,
            );
            // 顺序例外（rt_probe 行同款，F33/F42 分工）：醒后锁窗内先取戳、
            // 后 klock_exit——读点即 run 侧首段内核执行（被测段的下界锚）。
            let wv = berry_sched::wake_stamp_take();
            let now = berry_hal_aarch64::timer::cntvct();
            berry_hal_aarch64::kern_lock::klock_exit();
            assert!(r == WakeReason::Signaled,
                    "lat_slp: 醒因非 Signaled（Timeout = waker 漏醒——握手面破损）");
            assert!(wv != 0, "lat_slp: wake 戳缺位（note_wake 戳面破损）");
            *slot = match now.checked_sub(wv) {
                Some(l) => l,
                None => panic!("lat_slp: 负 wake→run（now={} < 戳={}）= 时序破损",
                               now, wv),
            };
        }
        samples.sort_unstable(); // core 面板全排序（32 元素，零分配；rt_probe 同形）
        // 分位 = 最近秩 ceil(p·n/100)（n=32：p50=s[15]/p90=s[28]/p99=s[31]，
        // p99==max 是 32 样本最近秩的诚实结果——rt_probe 注同款，勿为观感改
        // 次大值）。行包络：with_print_lock 整行拼完（G43；每批一行，
        // BENCHRT 同形先例）。
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"BENCHLAT,lane=ipc,n=");
            berry_hal_aarch64::uart_put_dec(LAT_SAMPLES as u64);
            berry_hal_aarch64::uart_puts(b",min=");
            berry_hal_aarch64::uart_put_dec(samples[0]);
            berry_hal_aarch64::uart_puts(b",p50=");
            berry_hal_aarch64::uart_put_dec(samples[15]);
            berry_hal_aarch64::uart_puts(b",p90=");
            berry_hal_aarch64::uart_put_dec(samples[28]);
            berry_hal_aarch64::uart_puts(b",p99=");
            berry_hal_aarch64::uart_put_dec(samples[31]);
            berry_hal_aarch64::uart_puts(b",max=");
            berry_hal_aarch64::uart_put_dec(samples[31]);
            berry_hal_aarch64::uart_puts(b"\n");
            berry_hal_aarch64::uart_puts(b"LATIPC ok n=");
            berry_hal_aarch64::uart_put_dec(LAT_SAMPLES as u64);
            berry_hal_aarch64::uart_puts(b"\n");
        });
        // C 形分叉：触发未装 = 一次性原形退场（bench --lat 单门）；已装 =
        // 回睡续批（批界即周期界——waker 拍后再发起恰 32 轮）。
        if LAT_TRIG_IPC_OBJ.load(core::sync::atomic::Ordering::Acquire) == 0 {
            break;
        }
    }
    berry_sched::exit_current()
}

/// lat waker（G3-4 IPC 路；G3-5 候选① C 形常驻化）：周期环「32 轮间隔
/// 纯睡 + `wake_matching` 唤醒 sleeper → 等 soakmon 拍后触发 → 下周期」。
///
/// - 间隔 = ¼ slice 纯睡（obj=0，唯一醒因 Timeout——间隔面的定时器唤醒
///   **不入** IPC 路测量窗：被测的是 sleeper 的 Signaled 唤醒）。
/// - 唤醒 = klock 窗内 `wake_matching(obj, LAT_EV_BIT)`（IPC send 尾的
///   唤醒面本体，IRQ 屏蔽窗契约同其真实调用面）；返回 1 = 恰唤醒 sleeper
///   （0 = sleeper 未在睡 = 握手竞速破损，L0 fail-loud 不静默重试）。
/// - P-B 抢占资格（G3-2 段①；f4 F15 改口——G3-2 谱系旧句失实）：8>0
///   sleeper 入 runqueue 即时抢占资格——但唤醒方不切换（本调用在 klock
///   屏蔽窗内无 tick），wake_matching 返回时 sleeper 仅就绪未续行；续行
///   待 waker 下轮间隔睡让出后 tick/yield 出选（n==1 断言由优先级出选
///   保真，无运行时影响）。
/// - **C 形触发等待**（evidence-g3-5recon.md 后继刀形 1，2026-11-05）：
///   boot 周期照跑（bench.py --lat 收割面零改动）后等 `LAT_TRIG_IPC_OBJ`
///   （soakmon 每拍行后 signal+wake_matching）。醒来同窗清触发位（§A61
///   清位纪律内核版：不清 = 恒真锁存下轮 poll 直醒变自旋；每事件恰一
///   等待者 = 无共享清位竞速）。静态 0（bench --lat 单门）= 原一次性形
///   退场。远界 480s（LAT_TRIG_FAR_S）：连漏 8 拍 = Timeout 醒因断言
///   fail-loud（soakmon 断流/周期竞速超 far）。
extern "C" fn task_lat_wak(arg: usize) -> ! {
    use berry_sched::WakeReason;
    let spacer = berry_hal_aarch64::timer::slice_cycles() / 4;
    let trig_far = LAT_TRIG_FAR_S * berry_hal_aarch64::timer::cntfrq();
    loop {
        for _ in 0..LAT_SAMPLES {
            berry_hal_aarch64::kern_lock::klock_enter();
            let r = berry_sched::block_current(
                0, 0,
                berry_hal_aarch64::timer::cntvct() + spacer,
            );
            berry_hal_aarch64::kern_lock::klock_exit();
            assert!(r == WakeReason::Timeout,
                    "lat_wak: 间隔睡醒因非 Timeout（obj=0 纯睡——跨表 wake 面破损）");
            berry_hal_aarch64::kern_lock::klock_enter();
            let n = berry_sched::wake_matching(arg, LAT_EV_BIT);
            berry_hal_aarch64::kern_lock::klock_exit();
            assert!(n == 1, "lat_wak: 唤醒数 {n} ≠ 1（sleeper 未在睡——首轮竞速面破损）");
        }
        // C 形：等 soakmon 拍后触发再发起下周期（0 = 一次性原形退场）。
        let trig = LAT_TRIG_IPC_OBJ.load(core::sync::atomic::Ordering::Acquire);
        if trig == 0 {
            break;
        }
        berry_hal_aarch64::kern_lock::klock_enter();
        // f4 F1 修（2026-11-05）：睡前锁窗内补位 poll——sched.rs block_current
        // 契约「调用方须已验条件不满足」前置补齐。soakmon 触发若已在本周期
        // 竞速窗内落位（signal 置位先于 wake_matching，waker 未在睡 = 位锁
        // 存于 Event），此处 load 查见即跳睡直取 = poll-first 追拍；未查见
        // 才睡——查位与入队同 KL 窗、写位与扫描同窗（event.rs 原子化纪律
        // 义务③），无丢唤醒面（trig 有效性同下 SAFETY 注）。
        let pending = unsafe {
            (*(trig as *mut crate::handle::ObjRef))
                .obj
                .as_event_mut()
                .expect("lat_wak: 触发 ObjRef 非 Event")
                .load()
                & LAT_TRIG_BIT
        } != 0;
        let mut r = WakeReason::Signaled;
        if !pending {
            r = berry_sched::block_current(
                trig, LAT_TRIG_BIT,
                berry_hal_aarch64::timer::cntvct() + trig_far,
            );
        }
        // SAFETY: trig = soakmon 门块置入 ht_soak（boot Box::leak 永生表）
        // 的 Event ObjRef——常驻任务生命周期内恒有效。block_current 返回
        // 已重取 KL（soakmon 包络同款），清位同窗后释放。
        unsafe {
            (*(trig as *mut crate::handle::ObjRef))
                .obj
                .as_event_mut()
                .expect("lat_wak: 触发 ObjRef 非 Event")
                .signal(LAT_TRIG_BIT, 0);
        }
        berry_hal_aarch64::kern_lock::klock_exit();
        assert!(r == WakeReason::Signaled,
                "lat_wak: 触发醒因非 Signaled（Timeout = 连漏 8 拍——soakmon 断流/竞速超 far）");
    }
    berry_sched::exit_current()
}

// ---- G3-4b：bench-lat SGI 路（EL0 用户对——内核任务对跨核被 place() 堵死
// 后的唯一可落形态；boot 门控 spawn 块见 main 尾段 SGI 门；载荷 =
// user.rs __user_latslp，测量钩子 = syscall.rs wait 醒来侧三落点）----

/// SGI 路 armed 门（boot SGI 门块置 true；缺席 = 钩子三落点恒短路——
/// 默认面每次 wait_one 只付一次寄存器比较）。Release 写：门块在 fleet
/// spawn 前落笔，thread_start 锁链保证 CPU1 侧可见序。
pub(crate) static LATSGI_ARMED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
/// SGI 路握手就绪面：wait 进入点钩子钉住的 sleeper Event ObjRef 地址
///（Release 写/Acquire 读）。也是 v1 无跨表 handle 传递下 waker 拿到
/// sleeper 进程私有表内对象的唯一桥。
pub(crate) static LATSGI_OBJ: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
/// SGI 路 wait 进入序号（每轮 wait_enter 递增——单调）。**跨 vCPU 握手序号
/// 面**：waker 轮询 `ENTER ≥ i+1` 才发信号——替代 guest 钟 spacer 盲 pacing
///（TCG 下 CPU0 的钟睡不保证 CPU1 vCPU 被宿主调度过——boot 高载饿副核，
/// sleeper 未及回睡即被下一轮信号 = n==0 竞速，首跑实录）。正确性根基 =
/// KL 串行：hook_enter 在 sleeper 的 SVC 屏蔽窗内执行，block_current 的
/// insert_sorted 先于 klock_release_switch——waker 取到 KL 时 sleeper
/// 必已入 SLEEPQ（观察 ENTER ≥ i+1 后取 KL = 无 TOCTOU 窗）。
pub(crate) static LATSGI_ENTER: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
/// SGI 路样本落柜计数（单写者 = sleeper 的 wait 醒来侧钩子 CPU1；waker
/// CPU0 Acquire 读到 32 = 全样本已发布——Release/Acquire 对 BUF 建
/// happens-before，单写者下计数即槽位）。
pub(crate) static LATSGI_DONE: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
/// SGI 路 sleeper 落核背书（wait_enter 钩子记 `cpu_id()`；waker 每轮断言
/// ==1〔f4 F3〕）。必要性：spread→CPU1 靠 `place()` 队列深度失衡启发，
/// 失衡不满足时静默留 CPU0 = lane=sgi 退化同核测量而 ENTER/n==1/DONE 全
/// 断言照过——跨核量级签名（p50 数量级差）此前只有人眼察觉；本原子把
/// 落核事实升为结构保证。发布序：Relaxed 先写，紧随的 ENTER fetch_add
///（Release）一并发布——waker Acquire 读到 ENTER 即读到本值。
pub(crate) static LATSGI_CPU: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
/// SGI 路样本柜（CPU1 写/CPU0 读；Relaxed 访问 + DONE 的 Release/Acquire
/// 配对提供跨核发布序）。
pub(crate) static LATSGI_BUF: [core::sync::atomic::AtomicU64; LAT_SAMPLES] =
    [const { core::sync::atomic::AtomicU64::new(0) }; LAT_SAMPLES];

/// SGI 路 wait 进入点钩子（`sys_object_wait_one` 解析并钉住 obj 后调用；
/// 调用面已过 `signals == LAT_SGI_BIT && LATSGI_ARMED` 双过滤）。
pub(crate) fn latsgi_wait_enter(obj: usize) {
    LATSGI_OBJ.store(obj, core::sync::atomic::Ordering::Release);
    LATSGI_CPU.store(
        berry_hal_aarch64::smp::cpu_id(),
        core::sync::atomic::Ordering::Relaxed,
    );
    LATSGI_ENTER.fetch_add(1, core::sync::atomic::Ordering::Release);
}

/// SGI 路 wait 醒来侧钩子（`sys_object_wait_one` 的 block_current 返回后
/// 调用——**run 侧读点本体**：醒后首段内核执行取戳+now，与 IPC 路
/// task_lat_slp 读点同定义）。非 Signaled 醒因不采样（重验/尾钩执法面）。
pub(crate) fn latsgi_wake(reason: berry_sched::WakeReason) {
    if reason != berry_sched::WakeReason::Signaled {
        return;
    }
    let wv = berry_sched::wake_stamp_take();
    assert!(wv != 0, "latsgi: wake 戳缺位（note_wake 戳面破损）");
    let now = berry_hal_aarch64::timer::cntvct();
    let lat = match now.checked_sub(wv) {
        Some(l) => l,
        None => panic!("latsgi: 负 wake→run（now={now} < 戳={wv}）= 时序破损"),
    };
    // 单写者（sleeper 的 SVC 路径 CPU1）：DONE 即本样本槽位，先存样本后
    // 发布计数（Release）——waker Acquire 读到计数即读到样本。
    let i = LATSGI_DONE.load(core::sync::atomic::Ordering::Relaxed);
    assert!(i < LAT_SAMPLES,
            "latsgi_wake: 样本柜索引 {i} ≥ {LAT_SAMPLES}（一轮多睡/位复用/改样本数类演化先在此 fail-loud，非静默越界写静态数组〔f4 F4〕）");
    LATSGI_BUF[i].store(lat, core::sync::atomic::Ordering::Relaxed);
    LATSGI_DONE.fetch_add(1, core::sync::atomic::Ordering::Release);
}

/// SGI 路 wait 返程尾钩子（`sys_object_wait_one` 出口调用；非 0 返回 =
/// 超时/错路 = waker 漏醒——L0 fail-loud，与 IPC 路醒因断言同族执法）。
pub(crate) fn latsgi_ret(ret: i64) {
    if ret != 0 {
        panic!("latsgi: wait 返程 ret={ret}（Timeout = waker 漏醒——握手面破损）");
    }
}

/// SGI 路 waker/master（G3-4b；G3-5 候选① C 形常驻化）：spawn EL0 舰队
/// （root 占位 + sleeper spread→CPU1，恰一次——A45 泄漏 × 周期 respawn =
/// 线性累积判死，侦察档三形裁决 C 形）→ 周期环「N 轮**等 sleeper wait
/// 进入序号** → Event 置位 + `wake_matching` 跨核唤醒」→ 收 32 样本 →
/// 全排序打印 `BENCHLAT,lane=sgi` + `LATSGI ok` → 复位样本柜 → 等
/// soakmon 拍后触发 → 下周期。
///
/// - **唤醒面 = sys_object_signal 尾同链**（`Event::signal(0, bit)` +
///   `wake_matching(addr, bit)`）：跨核睡的醒来重验（`signal_state` 重读
///   Event 态）须真置位才命中——纯 `wake_matching` 不写 Event 态即漏醒
///   （LAT_EV_BIT 注同源口径）。klock 窗内调用（真实调用面同屏蔽窗契约）。
/// - **跨 vCPU 握手 = 序号面非钟面**（首跑实录：guest 钟 spacer 盲 pacing
///   在 TCG boot 高载下饿副核 vCPU——CPU0 钟睡了 slice/4 而 CPU1 尚未跑
///   完上轮回睡，n==0 竞速 panic）。每轮先有界轮询 `LATSGI_ENTER ≥ 目标`
///   （hook_enter 在 sleeper 的 SVC 屏蔽窗内递增；block 的 insert_sorted
///   先于 klock_release_switch ⇒ waker 观察到序号后取 KL，sleeper 必已
///   在 SLEEPQ——KL 串行闭 TOCTOU 窗），再发信号。n==1 断言保留 = 终背书。
/// - **C 形绝对序号目标**（2026-11-05）：EL0 sleeper 永续等待不清零 →
///   ENTER 单调永续，轮目标 = cyc*32+i+1（boot 周期 cyc=0 照跑 = bench.py
///   --lat 收割面零改动）。每周期毕复位 LATSGI_DONE=0（单写者交接窗：
///   末样本已发布、sleeper 已回睡，下周期首轮 signal 前零写者——KL 串行
///   闭并发窗；latsgi_wake 的 i<LAT_SAMPLES 断言逐周期照执法）。
/// - 被测段 = note_wake 戳（CPU0 唤醒侧）→ SGI 到达尾延 → CPU1 park 出场
///   → 派发切回 → sleeper 醒后首段内核执行取戳。**勘正〔f4 F2〕：远端 RQ
///   入队与 SGI 发送（`enqueue_with_kick` 内含 send_sgi MMIO）在 wake_one_inner
///   实序中先于 note_wake 戳完成、不在被测段内**；IPC 路 = 同核直切段
///   （两 lane 同点打戳，对照差 = 尾延+出场+切回段的跨核增量）。
/// - 收尾等位：DONE 计数 Acquire 读到 32（有界轮询，超时 L0——TCG 副核
///   滞后同因，预算按 lag 容忍非按工作量）→ 排序打印 → 触发等待
///   （`LAT_TRIG_SGI_OBJ`，同 task_lat_wak 形——0 = bench --lat 单门
///   一次性原形退场）。
extern "C" fn task_latsgi_wak(_arg: usize) -> ! {
    use berry_sched::WakeReason;
    // 舰队 spawn（PP 同形：svc 链落本任务私有表，handle 常驻泄漏持有）。
    // root x0=0 占位即刻退；写者 x0=1 = sleeper spread→CPU1。
    let _fleet = storm_spawn_fleet("latsgi", crate::user::user_latslp_code(), 1, 1);
    // 轮询节拍 = ¼ slice 纯睡（obj=0，唯一醒因 Timeout——序号未到位时的
    // 让位等，不参与测量窗）。
    let spacer = berry_hal_aarch64::timer::slice_cycles() / 4;
    let trig_far = LAT_TRIG_FAR_S * berry_hal_aarch64::timer::cntfrq();
    let mut obj = 0usize;
    // 周期序（boot 周期 = 0 立跑；此后每 soakmon 拍一周期）。
    let mut cyc = 0usize;
    loop {
        for i in 0..LAT_SAMPLES {
            // 等 sleeper 第 cyc*32+i+1 次 wait 进入（单调 ≥——首轮兼就位
            // 握手；有界，超时 L0：sleeper 断链/err 早退同状收口）。
            let target = cyc * LAT_SAMPLES + i + 1;
            let mut enter = 0usize;
            for _ in 0..LATSGI_POLL_MAX {
                enter = LATSGI_ENTER.load(core::sync::atomic::Ordering::Acquire);
                if enter >= target {
                    break;
                }
                berry_hal_aarch64::kern_lock::klock_enter();
                let r = berry_sched::block_current(0, 0, berry_hal_aarch64::timer::cntvct() + spacer);
                berry_hal_aarch64::kern_lock::klock_exit();
                assert!(r == WakeReason::Timeout, "latsgi_wak: 等位睡醒因非 Timeout");
            }
            assert!(enter >= target,
                    "latsgi_wak: 周期 {cyc} 第 {} 轮 wait 进入序号超时（enter={enter}——sleeper 断链/err 早退）",
                    i + 1);
            // 落核结构背书（f4 F3）：ENTER 的 Release/Acquire 对同时发布了钩子
            // 先写的 CPU 落点——place() 失衡启发未跨核时在此 fail-loud，杜绝
            // lane=sgi 静默退化同核。
            let cpu = LATSGI_CPU.load(core::sync::atomic::Ordering::Acquire);
            assert!(cpu == 1,
                    "latsgi_wak: sleeper 落 CPU{cpu} ≠ 1（place() 未跨核——lane=sgi 将退化为同核测量）");
            if obj == 0 {
                obj = LATSGI_OBJ.load(core::sync::atomic::Ordering::Acquire);
            }
            berry_hal_aarch64::kern_lock::klock_enter();
            // SAFETY: OBJ = wait 进入点钩子钉住的活 ObjRef——deref 时 sleeper
            // 恒在睡（wait_one 的 retain 钉住覆盖全部睡眠轮次，§A28 跨睡眠
            // 版；C 形 sleeper 永续等待 = 钉住永不解除，比一次性形更强）；
            // 序号+KL 串行背书；n==1 断言即时复核。
            let objp = obj as *mut crate::handle::ObjRef;
            unsafe {
                (*objp)
                    .obj
                    .as_event_mut()
                    .expect("latsgi_wak: ObjRef 非 Event")
                    .signal(0, LAT_SGI_BIT);
            }
            let n = berry_sched::wake_matching(obj, LAT_SGI_BIT);
            berry_hal_aarch64::kern_lock::klock_exit();
            assert!(n == 1, "latsgi_wak: 唤醒数 {n} ≠ 1（sleeper 未在睡——握手竞速面破损）");
        }
        // 收尾等位：末轮样本由 CPU1 异步落柜（DONE Acquire 读 32 = 全发布）。
        let mut done = 0usize;
        for _ in 0..LATSGI_POLL_MAX {
            done = LATSGI_DONE.load(core::sync::atomic::Ordering::Acquire);
            if done == LAT_SAMPLES {
                break;
            }
            berry_hal_aarch64::kern_lock::klock_enter();
            let r = berry_sched::block_current(0, 0, berry_hal_aarch64::timer::cntvct() + spacer);
            berry_hal_aarch64::kern_lock::klock_exit();
            assert!(r == WakeReason::Timeout, "latsgi_wak: 收尾等位醒因非 Timeout");
        }
        assert!(done == LAT_SAMPLES,
                "latsgi_wak: 样本落柜超时（done={done} < {}——sleeper err 早退或挂死）",
                LAT_SAMPLES);
        let mut samples = [0u64; LAT_SAMPLES];
        for i in 0..LAT_SAMPLES {
            samples[i] = LATSGI_BUF[i].load(core::sync::atomic::Ordering::Relaxed);
        }
        samples.sort_unstable(); // 全排序精确分位（IPC 路同形；p99==max=最近秩诚实结果）
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"BENCHLAT,lane=sgi,n=");
            berry_hal_aarch64::uart_put_dec(LAT_SAMPLES as u64);
            berry_hal_aarch64::uart_puts(b",min=");
            berry_hal_aarch64::uart_put_dec(samples[0]);
            berry_hal_aarch64::uart_puts(b",p50=");
            berry_hal_aarch64::uart_put_dec(samples[15]);
            berry_hal_aarch64::uart_puts(b",p90=");
            berry_hal_aarch64::uart_put_dec(samples[28]);
            berry_hal_aarch64::uart_puts(b",p99=");
            berry_hal_aarch64::uart_put_dec(samples[31]);
            berry_hal_aarch64::uart_puts(b",max=");
            berry_hal_aarch64::uart_put_dec(samples[31]);
            berry_hal_aarch64::uart_puts(b"\n");
            berry_hal_aarch64::uart_puts(b"LATSGI ok n=");
            berry_hal_aarch64::uart_put_dec(LAT_SAMPLES as u64);
            berry_hal_aarch64::uart_puts(b"\n");
        });
        // C 形周期复位（交接窗安全性见任务注「C 形绝对序号目标」——
        // 复位先于下周期首轮 signal，窗内零 BUF/DONE 写者）。
        LATSGI_DONE.store(0, core::sync::atomic::Ordering::Release);
        cyc += 1;
        // C 形：等 soakmon 拍后触发再发起下周期（同 task_lat_wak 形；0 =
        // bench --lat 单门一次性原形退场——EL0 sleeper 不随退：480s wait
        // 超时的真兜底 = 内核 latsgi_ret 尾钩 L0 panic 先响〔死讯 fail-loud
        // 非 EL0 自回收——err 早退对超时不可达，f4 F7 改口〕；现网两
        // harness 均先杀 QEMU 收割，此路不触发）。
        let trig = LAT_TRIG_SGI_OBJ.load(core::sync::atomic::Ordering::Acquire);
        if trig == 0 {
            break;
        }
        berry_hal_aarch64::kern_lock::klock_enter();
        // f4 F1 修（2026-11-05）：睡前锁窗内补位 poll（同 task_lat_wak 形
        // ——sched.rs 契约前置 + 位锁存 poll-first 追拍实装；查位与入队同
        // KL 窗，无丢唤醒面）。
        let pending = unsafe {
            (*(trig as *mut crate::handle::ObjRef))
                .obj
                .as_event_mut()
                .expect("latsgi_wak: 触发 ObjRef 非 Event")
                .load()
                & LAT_TRIG_BIT
        } != 0;
        let mut r = WakeReason::Signaled;
        if !pending {
            r = berry_sched::block_current(
                trig, LAT_TRIG_BIT,
                berry_hal_aarch64::timer::cntvct() + trig_far,
            );
        }
        // SAFETY: 同 task_lat_wak 注——ht_soak 永生表 ObjRef，KL 窗内清位。
        unsafe {
            (*(trig as *mut crate::handle::ObjRef))
                .obj
                .as_event_mut()
                .expect("latsgi_wak: 触发 ObjRef 非 Event")
                .signal(LAT_TRIG_BIT, 0);
        }
        berry_hal_aarch64::kern_lock::klock_exit();
        assert!(r == WakeReason::Signaled,
                "latsgi_wak: 触发醒因非 Signaled（Timeout = 连漏 8 拍——soakmon 断流/竞速超 far）");
    }
    berry_sched::exit_current()
}

/// SGI 路有界轮询帽（就位/收尾两等位共用；¼ slice × 4096 ≈ 1024 slice ≈
/// 100s @10Hz 片频——sleeper 就位/回环实测 ≪ 单个 spacer，帽 = 故障时
/// fail-loud 上界非正常路径预算）。
const LATSGI_POLL_MAX: usize = 4096;

// ---- S-1：soakmon（soak 长跑心跳，boot 门控 spawn 块见 main 尾段；
// 设计 = docs/基准与压力测试设计-v1.0.md §11 + 落地实录。命名注记：sched.rs 的
// SOAK_PRINT_EVERY（金丝雀节流常量——探针族退役刀 2026-11-19 起由 balface::CANARY_PERIOD 继任）与 task_a 注释「SOAK=1 低噪 soak」是
// 历史名，与本文 soakmon 无关，勿混读）----

/// soakmon 的 fw_cfg 具名项名（门控键——soak.sh 专递
/// `-fw_cfg name=opt/berry/soak,string=1`；RT_PROBE_NAME 同款「两侧对读
/// 维护」纪律）。
const SOAK_PROBE_NAME: &str = "opt/berry/soak";

/// soakmon（S-1）：常驻心跳任务，每 60s（CNTVCT 周期口径）打一行
/// `SOAK t=<拍序> sw=<切换总数> sw0=<CPU0 切换> sw1=<CPU1 切换>
/// park0=<CPU0 park> park1=<CPU1 park> pages=<allocated_pages>
/// lost=<RX丢字> churn=<载荷vmo_create成功数>`
///（S-5d 心跳 v2 八字段 + S-5e M1 v2.1 追加第 9 字段——端到端防假绿）。
///
/// - 九字段全是现成计数器直读（`berry_sched::switches` = switches=N 金丝雀
///   两槽和快照〔2026-11-17 机会三起 switches() 求和〕；`smp::sw_park_readout` = S-5a per-CPU sw/park 四数〔跨核
///   volatile 单字读，谓词为严格递增/有界增量断言，无需一致快照〕；
///   `mm::frames().allocated_pages` = B-0/S-2 对账口径（D24 起
///   O(1) 水位原子读，口径由 buddy 对拍测试钉板）；`uart::rx_lost` =
///   console 环丢字；`syscall::soakload_churn_readout` = S-5e M1 载荷
///   进度计数〔churn 冻结 = svc 恒败/gen 顶格/写者被杀——soak-smp 断言
///   严格递增；单核 soak 无载荷恒 0 不断言〕）——零新锁零新打印面。宿主
///   断言分工：soak-smp = sw0/sw1 各自严格递增（对核冻死即红）+ park
///   增量有界 + churn 严格递增（载荷业务进度）；单核 soak.sh = 副核四数
///   恒零自证（sw1/park1 零活性；churn 恒 0 无载荷面）。
/// - 周期 = `60 * cntfrq()`（CNTFRQ_EL0 直读，QEMU virt=62.5MHz 不硬编码；
///   不走 slice_cycles——那是 0.1s slice 单位，60s 是墙钟语义直乘最诚实）。
/// - **首拍潜伏 5 周期**（落地取舍，闭合设计缺口；S-1 对抗审查 finding 1
///   由 3 周期加到 5）：设计断言「pages ∈ [首拍值, 首拍值+64]」以首拍为
///   基线，但无潜伏的首拍落在 60s vct（本机实测 ≈60s wall，历史半率机型
///   ≈120s）< smoke 实测全链 ~190s wall——boot 尾部瞬态（walk 子进程映像/
///   栈 unmap 真还、REAPQ 内核栈 dealloc）在首拍后退出 → pages 下穿首拍 =
///   假 FAIL。3 周期（首拍实测 ≈182s wall）在首验日志里恰贴 walk 尾部
///   末段（SOAK t=1 紧随 CD ok 之后落地）——宿主负载拉伸指令驱动的尾部
///   而计数器驱动的首拍不动，基线可落回收瞬态中段。5 周期（首拍
///   ≈300-600s wall）对 smoke worst 300s 帽 + 数十秒尾部 ≥1.6x 裕量，
///   让基线必落稳态之后；t 仍从 1 起——断言保持设计原文形状，宿主零状态。
/// - deadline 绝对网格 `t0 + (n+4)*period`（n 从 1 起）：漂移自校正（每拍
///   独立锚定在网格上，不随醒来时刻累积），60s 周期 >> 1 tick 唤醒粒度，
///   R-1 式漏整周期再锚结构性不发生（追不上 = 须连续漏 1500 万 tick）。
/// - 包络纪律（task_rt_probe 同款，S-2 E0 起升级 klock 包络，F33）：klock_enter
///   → block（续行锁窗）→ 醒因断言 + 读计数器 + **整行打印**（with_print_lock
///   拼行，G43）→ klock_exit。打印必须整行包络：IRQ 语境 switches=N 行
///   （canary 带 \n）若撕进 SOAK 行中段会碎字段（`sw=5switches=300`）→
///   宿主正则失配漏拍 = 断言假阴性。
///   行 ≤256B（v2.1 固定段 56B + 9 数值字段各至多 20 位 = 绝对界 236B）。
/// - **G3-5 候选① C 形拍后触发**（2026-11-05）：拍行打出后、同 klock 窗
///   内 signal+wake_matching 两路 lat 触发 Event（静态 0 = 未装，寄存器
///   比较零开销跳过）——BENCHLAT 周期行与 SOAK 拍行一一对应（宿主恰
///   N+1 行断言），周期时延即稳态受扰时延（被测对象本体）。
/// - 常驻不退出：活性心跳不是死线，超时醒 = 正常节拍（「服务端 wait 超时
///   是心跳不是死线」纪律的内核任务版）；私有表 + 哑 Event `Box::leak`
///   有意泄漏（有界、boot 生命周期）。醒因恒 Timeout（哑 Event 表私有、
///   无人 signal；非 Timeout = 跨表 wake 面破损 bug 路径）。
extern "C" fn task_soakmon(arg: usize) -> ! {
    use berry_sched::WakeReason;
    let period = 60 * berry_hal_aarch64::timer::cntfrq();
    let t0 = berry_hal_aarch64::timer::cntvct();
    let mut n: u64 = 0;
    loop {
        n += 1;
        // 首拍（n=1）→ t0+5*period；此后每拍 +1 周期（绝对网格，见任务注）。
        let deadline = t0 + (n + 4) * period;
        berry_hal_aarch64::kern_lock::klock_enter();
        let r = berry_sched::block_current(arg, SOAK_EV_BIT, deadline);
        // S-2 E0 包络升级（F33 同款，草案 §2.3）：醒因断言/计数器读在锁窗内
        //（block_current 返回前舞蹈已重取锁）；SOAK 行打印再包 with_print_lock
        //（G43 拼行——KERN→PRINT 单向嵌套合法；G3-1c-1 改版后包络 = preempt
        // 计数对不触 DAIF，本调用点在 klock 屏蔽窗内 = 出口跳检查点、屏蔽态
        // 原样维持——旧「had_irq=false 不误恢复」机制随 irqsave 包络退役）。
        assert!(r == WakeReason::Timeout,
                "soakmon: 醒因非 Timeout（哑 Event 永不置位——跨表 wake 面破损）");
        let sw = berry_sched::switches();
        // S-5d 心跳 v2（D4）：per-CPU sw/park 四数入行；S-5e M1 v2.1 追加 churn。
        let (sw0, sw1, park0, park1) = berry_hal_aarch64::smp::sw_park_readout();
        let pages = mm::allocated_pages() as u64;
        let lost = berry_hal_aarch64::uart::rx_lost() as u64;
        // S-5e M1（心跳 v2.1）：载荷业务进度第 9 字段——调度/内存面照绿而
        // churn 冻结 = svc 恒败/gen 顶格/写者被杀，端到端假绿在此开口。
        let churn = crate::syscall::soakload_churn_readout();
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"SOAK t=");
            berry_hal_aarch64::uart_put_dec(n);
            berry_hal_aarch64::uart_puts(b" sw=");
            berry_hal_aarch64::uart_put_dec(sw);
            berry_hal_aarch64::uart_puts(b" sw0=");
            berry_hal_aarch64::uart_put_dec(sw0);
            berry_hal_aarch64::uart_puts(b" sw1=");
            berry_hal_aarch64::uart_put_dec(sw1);
            berry_hal_aarch64::uart_puts(b" park0=");
            berry_hal_aarch64::uart_put_dec(park0);
            berry_hal_aarch64::uart_puts(b" park1=");
            berry_hal_aarch64::uart_put_dec(park1);
            berry_hal_aarch64::uart_puts(b" pages=");
            berry_hal_aarch64::uart_put_dec(pages);
            berry_hal_aarch64::uart_puts(b" lost=");
            berry_hal_aarch64::uart_put_dec(lost);
            berry_hal_aarch64::uart_puts(b" churn=");
            berry_hal_aarch64::uart_put_dec(churn);
            berry_hal_aarch64::uart_puts(b"\n");
        });
        // G3-5 候选① C 形：拍后触发两路 lat waker（恰在本拍行后——周期行
        // 与拍行一一对应）。锁窗序 = sys_object_signal 尾同链（signal 置位
        // → wake_matching；latsgi_wak 真实调用面同款）；n 不断言：waker
        // 周期竞速中未在等 = 位锁存 poll-first 自愈追拍（收割面恰 N+1 行
        // 断言兜形破，LAT_TRIG_IPC_OBJ 静态注）。SAFETY: 静态值 = 门块置入
        // ht_soak（boot Box::leak 永生表）的 Event ObjRef——本任务生命周期
        // 内恒有效。
        for trig in [&LAT_TRIG_IPC_OBJ, &LAT_TRIG_SGI_OBJ] {
            let t = trig.load(core::sync::atomic::Ordering::Acquire);
            if t != 0 {
                unsafe {
                    (*(t as *mut crate::handle::ObjRef))
                        .obj
                        .as_event_mut()
                        .expect("soakmon: 触发 ObjRef 非 Event")
                        .signal(0, LAT_TRIG_BIT);
                }
                berry_sched::wake_matching(t, LAT_TRIG_BIT);
            }
        }
        berry_hal_aarch64::kern_lock::klock_exit();
    }
}


// ---- 多核延杀门控探针（延杀刀，2026-12-05；fw_cfg `opt/berry/term`，须 `-smp 2`）----
//
// 钉的是「对核环上被标记的线程在它自己的核上死掉」的整条链。ktest 的三枚
// （TERMM/TERMH/TERMG）钉不依赖时序的机制面；这里补跨核与真钩子两样 ktest
// 造不出来的东西，并给三个消费点各一枚确定性样本。驱动任务 task_term_probe
// 在 CPU0 上跑（优先级 10），依次走：
// - 内核任务自标六形（K1、K1b、K2a、K2b、K3、K5）：子任务在自己的栈上给自己打
//   延杀标记（`kill_flag_self_kt`——造出「在 EL0 被对核标上」的同一状态），然后
//   各做一件事。K1 先打一个字符再一次不阻塞的系统调用（打印窗出口那个零锁
//   检查点——中断开着到达的形）；K1b 直接一次不阻塞的系统调用（系统调用派发
//   尾那个检查点——中断屏蔽态到达，真实用户线程被标之后最常走的形）；K2a
//   `thread_sleep`（0x37 类，SQ+双 RQ 在身、无 KL——须死在阻塞入口）；K2b
//   `object_wait_one`（0x2E 类，KL 在身——阻塞入口补包络的那一步）；K3 纯
//   忙转（只有 tick 够得着；它压过驱动的优先级，驱动轮询抢不走它的核）；K5
//   自己 `thread_exit`（自退链消费竞速标记）。
//   每形钉：子任务没从那次调用里返回、全局待办数回零、恰消费一次（K5 的标记由自退链
//   消费、四个计数不动），且不是那个子任务自己走不到的消费点（`pts=` 记各形实际走的
//   点：s 系统调用返回边界、t tick、b 阻塞入口、h 闲者收割、x 自退链；只作证据
//   ——各形钉的是「没从那次调用里返回、待办回零」，自标与下一步之间若恰被 tick
//   或更高优先级截走，走的是别的点也算死对）。K2b 另钉睡眠钉代放：它死在阻塞入口
//   时带着一枚在册的睡眠钉，死透之后事件对象只剩表槽那一枚引用。
// - K4：对核收割。CPU0 把一枚带冻结位（出选过滤——永不出选）的占位盒挂上
//   副核环、打标、发踢；副核须在闲窗把它收走——盒的入口没上过核、副核的
//   收割计数加一、副核槽的累计排水数上涨、踢的发送数加一。
// - S1：忙舰队群杀（真进程、真钩子）。root 加四个铺核忙线程，一秒后
//   `process_terminate(90)`：须返 0（对核线程不得假收口）；一返就查得到退出
//   码 90（返回面同步——对核线程在内核里等到死才返）；等到 TERMINATED、
//   全局待办数回零。另钉「带标者不出选」（出选律的延杀位）：窗内经 tick 死
//   的至多一枚——标记那一刻恰在副核上跑的那一个（延杀踢的直切只作用在 CPU0，
//   副核上正在跑的带标者等得到下一拍；留环的那三枚不出选，走收割）；带标者照
//   常出选时是「一人一片」，四枚写者就是四记，群杀方在内核里的同步等待被拖
//   成与带标人数成正比。terminating 门的钉板在 ktest TERMG（同步返回面下本
//   探针到不了那个窗）。
// - S2：冻结舰队群杀（terminate 被监督链用来杀冻结进程）。先 suspend 再
//   terminate(92)：冻结的 Ready 线程出选过滤得到，只有闲窗收割够得着。
// - S3：整进程退出（`process_exit`）。root 忙转约两秒后自己调 `process_exit(77)`：
//   对核上还在转的写者靠延杀，进程退出码须仍是 77（码随标记传给末线程的钩子）；
//   「带标者不出选」同 S1 钉一遍。
// - S4：让出舰队群杀。写者自旋约 300 微秒后 `thread_yield`、循环。量两件：被标的写者
//   照常死光（terminate 返 0、退出码 93、待办回零——让出这条路上没有卡死），以及忙核上
//   的每拍收割。让出臂本身（出选落空、让出者回 Ready——以 Running 留环既不出选也不被
//   收割、永远卡死，冷读第二轮抓的）在这一形里到不了：正在跑的写者被标之后先在下一拍
//   的检查点里死，副核上另有常驻的可出选者、出选不落空，`yp=` 实测恒 0，只作证据；
//   它的牙在 ktest TERMY 与 TERMH 形一（两层互为兜底）。收尾查两核的偷取无归属窗槽
//   都空（窗关必清）。
// 判决行 `TERM ok k=6 d1=<n> d2=<n> d3=<n> d4=<n> svc=<n> tick=<n> blk=<n> h0=<n> h1=<n> k1=<n> st=<n> k3dt=<n> yp=<n> pts=<六字母>`
// （`d1=` 到 `d4=` 是四支舰队窗内的延杀消费数，其余计数是全程增量，只作证据）；
// 任一判据不过打 `TERM FAIL <形> <细节>` 后退出，不 panic。tools/smoke-smp.sh
// 相 12 断言 `TERM gate on` 在席、`TERM ok` 恰一次、零 `TERM FAIL`、`k=` 恰 6、
// `d1=` 到 `d4=` 与 `k1=` 都不小于 1。
// 单核靴（同传门控键、配 `-smp 1`）只走内核任务自标六形：下面的 K4 与四支舰队
// 量的是对核环上的标记与收割，没有副核无从量。打
// `TERM ok k=6 1cpu svc=<n> tick=<n> blk=<n> h0=<n> pts=<六字母>` 后退出；多了一
// 条硬判据——K3 须在 tick 的检查点里自己走（见驱动循环尾注）。

/// `opt/berry/term` 的 fw_cfg 具名项名（门控键——注入口 = tools/smoke-smp.sh
/// 的相 12，手跑同传 `-fw_cfg name=opt/berry/term,string=1`，配 `-smp 2` 走全段；
/// 配 `-smp 1` 只走六形）。
const TERM_PROBE_NAME: &str = "opt/berry/term";

/// 驱动任务优先级（REAPLB 驱动同档）。
const TERM_PRIO_DRIVER: i32 = 10;
/// 自标形的子任务优先级（低于驱动：驱动一醒就抢回核）。
const TERM_PRIO_CHILD: i32 = 5;
/// K3 的优先级（压过全系统：内核任务最高 32）：这一形量的是「当前带标者至多再
/// 跑到下一拍」。低于谁就会被谁抢走核——带标者不出选，被抢走核的 K3 只会被
/// 闲窗收割（实抓：压过驱动、压不过开机演示的 16 与 32 时，量出来的就不是下一
/// 拍）。压过一切，自标之后没有任何检查点能换下它，只有下一拍够得着。
const TERM_PRIO_K3: i32 = 40;
/// 轮询步长（毫秒）与步数帽（120 步 = 6 秒）。
const TERM_POLL_MS: u64 = 50;
const TERM_POLL_STEPS: usize = 120;
/// 舰队起后让它铺开的时长（毫秒）。
const TERM_SETTLE_MS: u64 = 1000;
/// 等 TERMINATED 的帽（纳秒；TCG 半速下留足）。
const TERM_WAIT_NS: u64 = 20_000_000_000;
/// 自标形的码（按执行次序：K1 61、K1b 67、K2a 62、K2b 63、K3 64、K5 65；K4 的 66
/// 夹在中间不碍事）与 K4 的码——只作首因码往返，别处不消费。
const TERM_K_CODES: [i32; 6] = [61, 67, 62, 63, 64, 65];
const TERM_K4_CODE: i32 = 66;
/// 自标形的下标（子任务入口与驱动共用的名字；次序同 `TERM_K_CODES`）。
const TERM_IDX_K1: usize = 0;
const TERM_IDX_K1B: usize = 1;
const TERM_IDX_K2A: usize = 2;
const TERM_IDX_K2B: usize = 3;
const TERM_IDX_K3: usize = 4;
const TERM_IDX_K5: usize = 5;

/// 自标形的两个旗标（下标 = 形）：子任务已给自己打上标记；子任务从它不该
/// 返回的那一次调用里返回来了。
static TERM_K_FLAGGED: [core::sync::atomic::AtomicBool; 6] =
    [const { core::sync::atomic::AtomicBool::new(false) }; 6];
static TERM_K_RETURNED: [core::sync::atomic::AtomicBool; 6] =
    [const { core::sync::atomic::AtomicBool::new(false) }; 6];
/// K3 的空转圈数（tick 之后须停——证据面）。
static TERM_K3_SPINS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// K3 自标那一刻的计数器读数：驱动拿它量「自标到死」用了多久（判决行 `k3dt=`，
/// 只作证据——时长分不出「tick 的检查点里自己走」与「片燃尽让点、再被收割」，
/// 这一形钉的是消费点）。
static TERM_K3_FLAG_AT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// K4 的占位盒入口是否上过核（必须恒假）。
static TERM_K4_RAN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// K2b 子任务建的事件句柄（落在探针私有表里；驱动收场时查它的引用计数）。
static TERM_K2B_H: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 阻塞纯睡 `ms` 毫秒（驱动任务用；醒因须为 Timeout）。
fn term_sleep_ms(ms: u64) {
    use berry_sched::WakeReason;
    let freq = berry_hal_aarch64::timer::cntfrq();
    let deadline = berry_hal_aarch64::timer::cntvct().wrapping_add(freq / 1000 * ms);
    berry_hal_aarch64::kern_lock::klock_enter();
    let r = berry_sched::block_current(0, 0, deadline);
    berry_hal_aarch64::kern_lock::klock_exit();
    assert!(
        r == WakeReason::Timeout,
        "term: 驱动任务纯睡醒因非 Timeout（obj=0 无 signal 面——wake 面破损）"
    );
}

/// 判不过，带一个数（系统调用返回码一类）：先打一行 `TERM rc <形> <数>` 再走
/// [`term_fail`]——FAIL 行的细节是静态串，返回码这种一次一个值的诊断另起一行。
fn term_fail_rc(form: &[u8], detail: &[u8], rc: i64) -> ! {
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"\nTERM rc ");
        berry_hal_aarch64::uart_puts(form);
        // 有符号打：负返回码带负号与绝对值（`uart_put_dec` 只认无符号）。
        let sign: &[u8] = if rc < 0 { b"-" } else { b"" };
        berry_hal_aarch64::uart_puts(sign);
        berry_hal_aarch64::uart_put_dec(rc.unsigned_abs());
        berry_hal_aarch64::uart_puts(b"\n");
    });
    term_fail(form, detail)
}

/// 判不过：整行拼完 `TERM FAIL <形> <细节>` 后退出（不 panic——探针的 FAIL
/// 行就是冒烟的判据，停机行留给真正的内核断言）。
fn term_fail(form: &[u8], detail: &[u8]) -> ! {
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"\nTERM FAIL ");
        berry_hal_aarch64::uart_puts(form);
        berry_hal_aarch64::uart_puts(b" ");
        berry_hal_aarch64::uart_puts(detail);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    berry_sched::exit_current()
}

/// 自标形子任务的通用头：立旗、打标记。返真 = 首标成功。
///
/// 先立旗后打标：tick 恰落在打标之后、立旗之前时子任务当场死透、旗没
/// 立——驱动会把它误判成「子任务没给自己打标」而空等满帽。旗标立在前头，
/// 标没打成子任务还活着，下一条断言当场停机，不会带着假旗死掉。
fn term_self_flag(i: usize) -> bool {
    // SAFETY: 任务语境；本函数自取本核 RQ 锁窗；自标之后本任务不再依赖继续
    // 运行（三个消费点之一马上收它）。
    TERM_K_FLAGGED[i].store(true, core::sync::atomic::Ordering::Release);
    unsafe { berry_sched::kill_flag_self_kt(TERM_K_CODES[i]) }
}

/// K1：自标之后先打一个字符、再做一次不阻塞的系统调用——须死在系统调用返回
/// 边界（实际落在打印窗出口那个零锁检查点上：中断开着到达）。
extern "C" fn task_term_k1(_arg: usize) -> ! {
    use crate::abi_gen::NR_CLOCK_READ;
    let mut now: u64 = 0;
    assert!(term_self_flag(TERM_IDX_K1), "term K1: 自标须首标成功");
    // 先打一个字符再进系统调用：打印窗出口的检查点在**解蔽态**到达（任务态打印
    // 不动中断屏蔽）——带标者在系统调用返回边界死这一条，这里量的是中断开着的那
    // 个形；补包络之前先钉中断屏蔽那一手由此有牙（不钉，`kern_acquire` 的「解蔽
    // 态取锁」调试断言当场停机）。打印锁在检查点之前已经放掉。
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b".");
    });
    let _r = svc4(NR_CLOCK_READ as u64, 0, core::ptr::addr_of_mut!(now) as u64, 0);
    TERM_K_RETURNED[TERM_IDX_K1].store(true, core::sync::atomic::Ordering::Relaxed);
    berry_sched::exit_current()
}

/// K1b：自标之后直接一次不阻塞的系统调用，之前什么都不做——须死在系统调用派发尾
/// 那个零锁检查点上（中断屏蔽态到达）。真实用户线程被标之后最常走的就是这个形；
/// K1 量的是打印窗出口那个解蔽态的形，两个到达态各一枚样本。
extern "C" fn task_term_k1b(_arg: usize) -> ! {
    use crate::abi_gen::NR_CLOCK_READ;
    let mut now: u64 = 0;
    assert!(term_self_flag(TERM_IDX_K1B), "term K1b: 自标须首标成功");
    let _r = svc4(NR_CLOCK_READ as u64, 0, core::ptr::addr_of_mut!(now) as u64, 0);
    TERM_K_RETURNED[TERM_IDX_K1B].store(true, core::sync::atomic::Ordering::Relaxed);
    berry_sched::exit_current()
}

/// K2a：自标之后 `thread_sleep`（0x37 类：SQ+双 RQ 在身、无 KL）——须死在
/// 阻塞入口（包络补 REAPQ 再取 KL）。
extern "C" fn task_term_k2a(_arg: usize) -> ! {
    use crate::abi_gen::{NR_CLOCK_READ, NR_THREAD_SLEEP};
    let mut now: u64 = 0;
    assert_eq!(
        svc4(NR_CLOCK_READ as u64, 0, core::ptr::addr_of_mut!(now) as u64, 0),
        0,
        "term K2a: clock_read"
    );
    assert!(term_self_flag(TERM_IDX_K2A), "term K2a: 自标须首标成功");
    let _r = svc4(
        NR_THREAD_SLEEP as u64,
        now.wrapping_add(TERM_WAIT_NS),
        0,
        0,
    );
    TERM_K_RETURNED[TERM_IDX_K2A].store(true, core::sync::atomic::Ordering::Relaxed);
    berry_sched::exit_current()
}

/// K2b：自标之后 `object_wait_one` 一个没置位的事件（0x2E 类：SQ+双 RQ、KL
/// 在身）——须死在阻塞入口（KL 先放、补 REAPQ、KL 再取；登记在册的睡眠钉
/// 由自退链代放）。
extern "C" fn task_term_k2b(_arg: usize) -> ! {
    use crate::abi_gen::{NR_CLOCK_READ, NR_EVENT_CREATE, NR_OBJECT_WAIT_ONE};
    let mut now: u64 = 0;
    let mut h: u32 = 0;
    let mut obs: u64 = 0;
    assert_eq!(
        svc4(NR_EVENT_CREATE as u64, 0, core::ptr::addr_of_mut!(h) as u64, 0),
        0,
        "term K2b: event_create"
    );
    TERM_K2B_H.store(h, core::sync::atomic::Ordering::Relaxed);
    assert_eq!(
        svc4(NR_CLOCK_READ as u64, 0, core::ptr::addr_of_mut!(now) as u64, 0),
        0,
        "term K2b: clock_read"
    );
    assert!(term_self_flag(TERM_IDX_K2B), "term K2b: 自标须首标成功");
    let _r = svc6(
        NR_OBJECT_WAIT_ONE as u64,
        h as u64,
        1 << 35,
        now.wrapping_add(TERM_WAIT_NS),
        core::ptr::addr_of_mut!(obs) as u64,
        0,
        0,
    );
    TERM_K_RETURNED[TERM_IDX_K2B].store(true, core::sync::atomic::Ordering::Relaxed);
    berry_sched::exit_current()
}

/// K3：自标之后纯忙转（不进系统调用）——够得着它的调度点只有 tick：tick 里的检查点，
/// 或者片燃尽后的强制让点（被换下核，再被收割）。两条路都落在下一拍，分它们靠消费
/// 点，不靠时长。
extern "C" fn task_term_k3(_arg: usize) -> ! {
    // 先把自己的时间片续成四倍（白盒：经 ktest 口读回当前任务再写它的片），再自标。
    // tick 每拍至多扣掉「上一拍到这一拍」的时长，四倍的片保证 K3 死的那一拍照样剩着片
    // ——「自死不等片燃尽」于是有了定判据：它的死若记在「片恰好燃尽」那枚计数上，就是
    // 自死被挪进了片燃尽支（单核靴里驱动按这个判）。屏蔽窗内读回并原样放回，窗内禁切换。
    let daif = berry_hal_aarch64::irq_save();
    berry_hal_aarch64::disable_irq();
    let me = berry_sched::current_set_kt(core::ptr::null_mut());
    berry_sched::current_set_kt(me);
    assert!(!me.is_null(), "term K3: 读不到当前任务");
    // SAFETY: `me` 是此刻在本核上跑的当前任务（上面刚从 CURRENT 读回并原样放回，上面已断
    // 非空）；屏蔽窗内单写者。
    unsafe {
        (*me).slice_left = 4 * berry_hal_aarch64::timer::slice_cycles();
    }
    berry_hal_aarch64::irq_restore(daif);
    assert!(term_self_flag(TERM_IDX_K3), "term K3: 自标须首标成功");
    TERM_K3_FLAG_AT.store(
        berry_hal_aarch64::timer::cntvct(),
        core::sync::atomic::Ordering::Relaxed,
    );
    loop {
        TERM_K3_SPINS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        core::hint::spin_loop();
    }
}

/// K5：自标之后自己 `thread_exit`——自退链消费竞速标记（全局待办数须回零）。
extern "C" fn task_term_k5(_arg: usize) -> ! {
    use crate::abi_gen::NR_THREAD_EXIT;
    assert!(term_self_flag(TERM_IDX_K5), "term K5: 自标须首标成功");
    let _r = svc4(NR_THREAD_EXIT as u64, 0, 0, 0);
    TERM_K_RETURNED[TERM_IDX_K5].store(true, core::sync::atomic::Ordering::Relaxed);
    berry_sched::exit_current()
}

/// K4 的占位盒入口：上核即记旗标（判据是恒假），然后空转兜底。
extern "C" fn task_term_k4_dummy(_arg: usize) -> ! {
    TERM_K4_RAN.store(true, core::sync::atomic::Ordering::Relaxed);
    loop {
        core::hint::spin_loop();
    }
}

/// 驱动任务（CPU0，优先级 10）：先等开机验收链走完，再依次走内核任务自标
/// 六形、K4 对核收割、S1 忙舰队群杀、S2 冻结舰队群杀、S3 整进程退出、S4 让出舰队
/// 群杀，打判决行后退出。
/// 判据不过即打 `TERM FAIL <形> <细节>` 退出（见各段注）。`arg` = 探针私有
/// 句柄表的地址（驱动与自标形子任务共用；舰队三 handle 也落在这张表里，
/// 随表常驻——lb_master 同合同）。
extern "C" fn task_term_probe(arg: usize) -> ! {
    use crate::abi_gen::{
        NR_CLOCK_READ,
        NR_HANDLE_CLOSE,
        NR_OBJECT_WAIT_ONE,
        NR_PROCESS_GET_EXIT_CODE,
        NR_PROCESS_SUSPEND,
        NR_PROCESS_TERMINATE,
        SIGNAL_TERMINATED,
    };
    use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};

    /// 起一枚自标形子任务（运行期 spawn 须 IRQ 屏蔽——ai_bench_round 同款
    /// klock 包络）；它与驱动共用探针私有表。
    fn spawn_child(entry: extern "C" fn(usize) -> !, tag: usize, prio: i32) {
        berry_hal_aarch64::kern_lock::klock_enter();
        berry_sched::spawn_with_tag(entry, 0, b"term_k", prio, tag);
        berry_hal_aarch64::kern_lock::klock_exit();
    }

    /// 等全局延杀待办数回零，至多 `TERM_POLL_STEPS` 步；返真 = 等到了。
    fn wait_pending_zero() -> bool {
        for _ in 0..TERM_POLL_STEPS {
            if berry_sched::kill_pending_total() == 0 {
                return true;
            }
            term_sleep_ms(TERM_POLL_MS);
        }
        berry_sched::kill_pending_total() == 0
    }

    /// 等子任务给自己打上标记（旗标是粘的：它上标之后马上死透也看得到）。
    fn wait_flagged(i: usize) -> bool {
        for _ in 0..TERM_POLL_STEPS {
            if TERM_K_FLAGGED[i].load(Acquire) {
                return true;
            }
            term_sleep_ms(TERM_POLL_MS);
        }
        TERM_K_FLAGGED[i].load(Acquire)
    }

    /// 当前单调时钟（纳秒）。
    fn now_ns() -> u64 {
        let mut now: u64 = 0;
        assert_eq!(
            svc4(NR_CLOCK_READ as u64, 0, core::ptr::addr_of_mut!(now) as u64, 0),
            0,
            "term: clock_read"
        );
        now
    }

    /// 等进程 `hp` 的 TERMINATED（帽 `TERM_WAIT_NS`），返系统调用返回码。
    fn wait_terminated(hp: u32) -> i64 {
        let mut obs: u64 = 0;
        svc6(
            NR_OBJECT_WAIT_ONE as u64,
            hp as u64,
            SIGNAL_TERMINATED,
            now_ns().wrapping_add(TERM_WAIT_NS),
            core::ptr::addr_of_mut!(obs) as u64,
            0,
            0,
        )
    }

    /// 读进程 `hp` 的退出码（返 `(返回码, 码)`）。
    fn exit_code_of(hp: u32) -> (i64, i32) {
        let mut code: i32 = 0;
        let rc = svc4(
            NR_PROCESS_GET_EXIT_CODE as u64,
            hp as u64,
            core::ptr::addr_of_mut!(code) as u64,
            0,
        );
        (rc, code)
    }

    let tag = arg;
    let freq = berry_hal_aarch64::timer::cntfrq();
    // 让路：等开机验收链走完（REAPLB/REAPSMP 同款）——自标形的轮询与 K3 的忙
    // 转不压还没走完的链。
    let _ = wait_intent_chain(freq * REAPLB_WAIT_MS / 1000, REAPLB_WAIT_STEPS);

    let (svc0, tick0, blk0) = berry_sched::kill_ckpt_counts();
    let h0_base = berry_sched::kill_harvests(0);
    let h1_base = berry_sched::kill_harvests(1);
    let k1_base = berry_sched::kill_kicks(1);
    let st_base = berry_sched::lb_stats().2;
    if berry_sched::kill_pending_total() != 0 {
        term_fail(b"pre", b"pending-not-zero-at-start");
    }

    // ── 内核任务自标六形：K1、K1b 系统调用返回边界（两种到达态）、K2a/K2b 阻塞入口
    //    （两种锁类）、K3 tick、K5 自退链消费。────────────────────────────────────
    const ENTRIES: [extern "C" fn(usize) -> !; 6] = [
        task_term_k1,
        task_term_k1b,
        task_term_k2a,
        task_term_k2b,
        task_term_k3,
        task_term_k5,
    ];
    const NAMES: [&[u8]; 6] = [b"K1", b"K1b", b"K2a", b"K2b", b"K3", b"K5"];
    // 自标之后没有不阻塞的系统调用——不得经系统调用返回边界死。K3 除外：它不进系统
    // 调用，但串口接收一类的中断出口也走同一个检查点，窗里来一发就经它死——那一枚
    // 算死对了地方；K3 钉的是单核靴里不得经收割、不得等到片燃尽（见循环尾）。
    const NO_SVC: [bool; 6] = [false, false, true, true, false, true];
    // 自标之后没有阻塞调用——不得经阻塞入口死。
    const NO_BLOCK: [bool; 6] = [true, true, false, false, true, true];
    // 标记由自退链消费，四个计数都不动。
    const SELF_EXIT: [bool; 6] = [false, false, false, false, false, true];
    let mut kpass = 0usize;
    // 六形各是从哪一个消费点走的（`s` 系统调用返回边界、`t` tick、`b` 阻塞入口、
    // `h` 闲者收割）——只作证据。自标与下一步之间只隔几条指令，tick 恰落在那里、
    // 或被更高优先级的任务抢去核（带标者不出选，它不会再上核）再被闲窗收割，都算
    // 死对了地方，不算红。各形真正钉的是下面三条硬判据：没从那次调用里返回、
    // 待办回零、恰消费一次。
    let mut points = [b'-'; 6];
    // K3 自标到死的毫秒数（判决行 `k3dt=`，只作证据）。
    let mut k3dt_ms: u64 = 0;
    for i in 0..6 {
        TERM_K_FLAGGED[i].store(false, Release);
        TERM_K_RETURNED[i].store(false, Release);
        let (s0, t0, b0) = berry_sched::kill_ckpt_counts();
        let hv0 = berry_sched::kill_harvests(0) + berry_sched::kill_harvests(1);
        let se0 = berry_sched::kill_tick_at_expiry();
        spawn_child(
            ENTRIES[i],
            tag,
            if i == TERM_IDX_K3 { TERM_PRIO_K3 } else { TERM_PRIO_CHILD },
        );
        let flagged = wait_flagged(i);
        // K3 压过驱动：自标之后驱动一直被压着，直到它死透才续行到这一行——这里读
        // 的时刻就是它死的时刻（上下只差退出链的尾巴）。
        let t_dead = berry_hal_aarch64::timer::cntvct();
        let zero = wait_pending_zero();
        // 再让一步：万一它还活着，这一步里它有机会从那次调用里返回。
        term_sleep_ms(TERM_POLL_MS);
        let returned = TERM_K_RETURNED[i].load(Acquire);
        let (s1, t1, b1) = berry_sched::kill_ckpt_counts();
        let got = (
            s1 - s0,
            t1 - t0,
            b1 - b0,
            (berry_sched::kill_harvests(0) + berry_sched::kill_harvests(1)) - hv0,
        );
        if !flagged {
            term_fail(NAMES[i], b"child-not-flagged");
        }
        if returned {
            term_fail(NAMES[i], b"child-returned-from-call");
        }
        if !zero {
            term_fail(NAMES[i], b"pending-not-zero");
        }
        // 恰消费一次，且不可能是这个子任务自己走不到的哪个消费点（上面三张表）。
        // K5 例外：它的标记由自退链消费，四个计数都不动——tick 恰好落在自标与那条
        // 系统调用之间时才经检查点，至多一次。
        let total = got.0 + got.1 + got.2 + got.3;
        if (!SELF_EXIT[i] && total != 1) || (SELF_EXIT[i] && total > 1) {
            term_fail(NAMES[i], b"consume-count");
        }
        if (NO_SVC[i] && got.0 != 0) || (NO_BLOCK[i] && got.2 != 0) {
            term_fail(NAMES[i], b"consume-point");
        }
        if i == TERM_IDX_K3 {
            let freq = berry_hal_aarch64::timer::cntfrq();
            let dt = t_dead.wrapping_sub(TERM_K3_FLAG_AT.load(Relaxed));
            k3dt_ms = dt / (freq / 1000);
            // 「自死不等片燃尽」（单核靴里是硬判据）：K3 的片续成了四倍，它死的那一拍若
            // 记在「片恰好燃尽」上，就是自死被挪进了片燃尽支——那一形下带标的当前者要
            // 白跑到片尽，群杀方在内核里的等待跟着拖长。
            if !berry_hal_aarch64::smp::par_enabled()
                && berry_sched::kill_tick_at_expiry() != se0
            {
                term_fail(b"K3", b"died-at-slice-expiry");
            }
        }
        if i == TERM_IDX_K2B {
            // 睡眠钉代放的钉板：K2b 死在阻塞入口时带着一枚在册的睡眠钉（等
            // 事件那一枚跨睡眠引用），自退链须代放。放掉了 = 事件对象只剩表槽
            // 那一枚引用；漏放 = 多一枚永不归还的引用（对象永活）。
            // SAFETY: `tag` 是启动期 `Box::leak` 常驻表的地址（驱动任务的实参，
            // 见 `task_term_probe` 头注）；此刻没有别的执行流在用这张表。
            let table = unsafe { &*(tag as *const crate::handle::HandleTable) };
            let Ok((obj, _)) = table.get_raw(
                TERM_K2B_H.load(Acquire),
                crate::handle::ObjType::Event,
                0,
            ) else {
                term_fail(b"K2b", b"event-handle-lookup");
            };
            if unsafe { (*obj.as_ptr()).refcount() } != 1 {
                term_fail(b"K2b", b"sleep-pin-not-released");
            }
        }
        points[i] = match (SELF_EXIT[i], got.0, got.1, got.2, got.3) {
            (true, 0, 0, 0, 0) => b'x',
            (_, 1, 0, 0, 0) => b's',
            (_, 0, 1, 0, 0) => b't',
            (_, 0, 0, 1, 0) => b'b',
            (_, 0, 0, 0, 1) => b'h',
            _ => b'?',
        };
        // K3 的消费点（单核靴里是硬判据）：带标的当前者须在 tick 的检查点里自己走。这里
        // 只判 `h`（经收割）；其余字母上面的硬判据已经拦住（恰消费一次、不得经阻塞入口）。
        // 撤掉 tick 里的这一处，它只剩片燃尽让点一条路——被换下核、再被收割（`h`）。两条
        // 路都落在下一拍，时长分不出，消费点分得出。单核靴里没有跨核重调度的直切、也没有
        // 严格更高者，带标的当前者离开核的路只剩 tick，这一判据因此是定的。双核靴里重
        // 调度中断可以正当地先把带标的当前者换下核（出选排除它，换上的任务接着跑，它随
        // 后被收割）——那一靴的消费点不定，只留证据。
        if i == TERM_IDX_K3 && !berry_hal_aarch64::smp::par_enabled() && points[i] == b'h' {
            term_fail(b"K3", b"harvested-not-checkpoint");
        }
        kpass += 1;
    }

    // 单核靴到这里为止（头注）：打自己的判决行退出。
    if !berry_hal_aarch64::smp::par_enabled() {
        let (svc1, tick1, blk1) = berry_sched::kill_ckpt_counts();
        let h01 = berry_sched::kill_harvests(0) - h0_base;
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"\nTERM ok k=");
            berry_hal_aarch64::uart_put_dec(kpass as u64);
            berry_hal_aarch64::uart_puts(b" 1cpu svc=");
            berry_hal_aarch64::uart_put_dec((svc1 - svc0) as u64);
            berry_hal_aarch64::uart_puts(b" tick=");
            berry_hal_aarch64::uart_put_dec((tick1 - tick0) as u64);
            berry_hal_aarch64::uart_puts(b" blk=");
            berry_hal_aarch64::uart_put_dec((blk1 - blk0) as u64);
            berry_hal_aarch64::uart_puts(b" h0=");
            berry_hal_aarch64::uart_put_dec(h01 as u64);
            berry_hal_aarch64::uart_puts(b" pts=");
            berry_hal_aarch64::uart_puts(&points);
            berry_hal_aarch64::uart_puts(b"\n");
        });
        berry_sched::exit_current()
    }

    // ── K4：对核收割。占位盒带冻结位（出选过滤——永不出选、偷取过滤也不取
    //    无地址空间的盒），挂副核环、打标、发踢；副核须在闲窗把它收走。──────
    TERM_K4_RAN.store(false, Release);
    let k4: &mut berry_sched::Task = alloc::boxed::Box::leak(berry_sched::Task::new_kernel_with_as(
        task_term_k4_dummy,
        0,
        b"termk4",
        0,
        0,
    ));
    k4.held_locks |= berry_sched::HELD_FROZEN;
    let h1_before = berry_sched::kill_harvests(1);
    let k1_before = berry_sched::kill_kicks(1);
    let reaped1_before = berry_sched::reapq_len_reaped_cpu(1).1;
    berry_hal_aarch64::kern_lock::klock_enter();
    // SAFETY: boot 之后的运行期屏蔽窗；`k4` 是上一行 `Box::leak` 所出的独占盒
    // （不在任何环或队列上）。挂副核环是测试在受控地破例（无表内核任务不跨核
    // 运行是放置律④）：盒带冻结位永不出选，只等收割；标记与踢走生产同一函数。
    unsafe {
        berry_sched::rq_link_kt(1, k4 as *mut berry_sched::Task);
        assert!(
            berry_sched::kill_mark_kt(k4 as *mut berry_sched::Task, TERM_K4_CODE),
            "term K4: 打标须首标成功"
        );
        berry_sched::kill_kick_kt(1);
    }
    berry_hal_aarch64::kern_lock::klock_exit();
    let zero = wait_pending_zero();
    // 再让一步才读收割计数：收割是先消费标记（全局待办数在这里回零）、后走收口、
    // 最后才给收割计数加一——待办数刚回零就读，读到的是还没加的旧值（lockdep 内核
    // 上收口慢，窗口大，12-05 实抓一次假红）。
    term_sleep_ms(TERM_POLL_MS);
    if TERM_K4_RAN.load(Acquire) {
        term_fail(b"K4", b"box-ran");
    }
    if !zero {
        term_fail(b"K4", b"not-harvested-by-cpu1");
    }
    if berry_sched::kill_harvests(1) != h1_before + 1 {
        term_fail(b"K4", b"harvest-count");
    }
    if berry_sched::kill_kicks(1) != k1_before + 1 {
        term_fail(b"K4", b"kick-count");
    }
    let mut drained = false;
    for _ in 0..TERM_POLL_STEPS {
        if berry_sched::reapq_len_reaped_cpu(1).1 >= reaped1_before + 1 {
            drained = true;
            break;
        }
        term_sleep_ms(TERM_POLL_MS);
    }
    if !drained {
        term_fail(b"K4", b"not-drained-by-cpu1");
    }

    // ── S1：忙舰队群杀。root 加四个铺核忙线程，一秒后 terminate(90)。──────
    let (hp, _hv, _hd) = fleet_spawn("T", 4, || {
        storm_spawn_fleet("T", crate::user::user_lb_code(), 4, 0)
    });
    term_sleep_ms(TERM_SETTLE_MS);
    let (s0, t0, b0) = berry_sched::kill_ckpt_counts();
    let hv0 = berry_sched::kill_harvests(0) + berry_sched::kill_harvests(1);
    let rc = svc4(NR_PROCESS_TERMINATE as u64, hp as u64, 90, 0);
    if rc != 0 {
        term_fail(
            b"S1",
            b"terminate-rc-not-zero",
        );
    }
    // 返回面同步（延杀刀的合同）：terminate 一返进程就退了——立刻查得到首因码
    // （预缺页自测第 38 行靠的就是这一条：对核线程在内核里等到死才返）。
    let (rc, code) = exit_code_of(hp);
    if rc != 0 || code != 90 {
        term_fail(b"S1", b"exit-code-not-visible-on-return");
    }
    let rc = wait_terminated(hp);
    if rc != 0 {
        term_fail(
            b"S1",
            b"no-terminated",
        );
    }
    let (rc, code) = exit_code_of(hp);
    if rc != 0 || code != 90 {
        term_fail(b"S1", b"exit-code");
    }
    if !wait_pending_zero() {
        term_fail(b"S1", b"pending-not-zero");
    }
    term_sleep_ms(TERM_POLL_MS);
    let (s1, t1, b1) = berry_sched::kill_ckpt_counts();
    // 带标者不出选（出选律的延杀位）：窗内经 tick 死的至多一枚——标记那一刻
    // 恰在副核上跑的那一个（发起群杀的驱动在 CPU0 上，CPU0 环上的写者都是
    // Ready，本核臂当场摘杀，不走延杀；延杀踢的直切只作用在 CPU0，副核上那一
    // 枚多数在下一拍自己死；偶有一窗零记 tick、多一枚收割——tick 里超时唤醒出口
    // 的直切检查点排在自死之前，醒来的睡者若严格更高，会把不出选的当前者先换下
    // 核，它随后走收割。留环的带标者不上核，只走收割；
    // 带标者照常出选时是「一人一片」，留环几枚就是几记。
    if t1 - t0 > 1 {
        term_fail(b"S1", b"tick-deaths-unbounded");
    }
    let deferred = (s1 - s0) + (t1 - t0) + (b1 - b0)
        + (berry_sched::kill_harvests(0) + berry_sched::kill_harvests(1) - hv0);
    if deferred == 0 {
        term_fail(
            b"S1",
            b"no-deferred-death",
        );
    }

    // ── S2：冻结舰队群杀。先 suspend（全部线程置冻结位、留环），让带冻结位
    //    的 Running 者烧完片、副核落 park，再 terminate(92)。冻结的 Ready 线程
    //    出选过滤得到，只有闲窗收割够得着。──────────────────────────────────
    let (hp2, _hv2, _hd2) = fleet_spawn("F", 4, || {
        storm_spawn_fleet("F", crate::user::user_lb_code(), 4, 0)
    });
    term_sleep_ms(TERM_SETTLE_MS);
    let mut tok: u32 = 0;
    let rc = svc6(
        NR_PROCESS_SUSPEND as u64,
        hp2 as u64,
        0,
        core::ptr::addr_of_mut!(tok) as u64,
        0,
        0,
        0,
    );
    if rc != 0 {
        // 12-06 一趟 lockdep 探针靴红在这里（约四十分之一的靴）；返回码当时没留——
        // 现在另起一行打出来，下次红就知道是忙、坏状态还是没数到。
        term_fail_rc(b"S2", b"suspend-rc-not-zero", rc);
    }
    term_sleep_ms(TERM_SETTLE_MS);
    let (s0, t0, b0) = berry_sched::kill_ckpt_counts();
    let hv0 = berry_sched::kill_harvests(0) + berry_sched::kill_harvests(1);
    let rc = svc4(NR_PROCESS_TERMINATE as u64, hp2 as u64, 92, 0);
    if rc != 0 {
        term_fail(b"S2", b"terminate-rc-not-zero");
    }
    let (rc, code) = exit_code_of(hp2);
    if rc != 0 || code != 92 {
        term_fail(b"S2", b"exit-code-not-visible-on-return");
    }
    let rc = wait_terminated(hp2);
    if rc != 0 {
        term_fail(
            b"S2",
            b"no-terminated",
        );
    }
    let (rc, code) = exit_code_of(hp2);
    if rc != 0 || code != 92 {
        term_fail(b"S2", b"exit-code");
    }
    if !wait_pending_zero() {
        term_fail(b"S2", b"pending-not-zero");
    }
    term_sleep_ms(TERM_POLL_MS);
    let (s2, t2, b2) = berry_sched::kill_ckpt_counts();
    let deferred2 = (s2 - s0) + (t2 - t0) + (b2 - b0)
        + (berry_sched::kill_harvests(0) + berry_sched::kill_harvests(1) - hv0);
    if deferred2 == 0 {
        term_fail(b"S2", b"no-deferred-death");
    }
    // 令牌收掉：目标已退之后的 thaw 面不崩（ thaw 扫不到任务、对象仍被令牌钉着）。
    let rc = svc4(NR_HANDLE_CLOSE as u64, tok as u64, 0, 0);
    if rc != 0 {
        term_fail(b"S2", b"close-token-rc-not-zero");
    }

    // ── S3：整进程退出（`process_exit`）。root 忙转约两秒后自己调
    //    `process_exit(77)`——它当场走，对核上还在转的四个写者靠延杀；末线程必是
    //    写者之一，进程退出码须仍是 77（process_exit 把自己的码传给延杀的兄弟——
    //    旧口径给兄弟传 0，末线程落在对核时进程码就成了 0）。──────────────────
    let (hp3, _hv3, _hd3) = fleet_spawn("X", 4, || {
        storm_spawn_fleet("X", crate::user::user_termx_code(), 4, 1)
    });
    let (s0, t0, b0) = berry_sched::kill_ckpt_counts();
    let hv0 = berry_sched::kill_harvests(0) + berry_sched::kill_harvests(1);
    let rc = wait_terminated(hp3);
    if rc != 0 {
        term_fail(b"S3", b"no-terminated");
    }
    let (rc, code) = exit_code_of(hp3);
    if rc != 0 || code != 77 {
        term_fail(b"S3", b"exit-code");
    }
    if !wait_pending_zero() {
        term_fail(b"S3", b"pending-not-zero");
    }
    term_sleep_ms(TERM_POLL_MS);
    let (s3, t3, b3) = berry_sched::kill_ckpt_counts();
    // 「带标者不出选」同 S1：发 process_exit 的 root 在自己的核上，对核上至多
    // 一枚写者正在跑。
    if t3 - t0 > 1 {
        term_fail(b"S3", b"tick-deaths-unbounded");
    }
    let deferred3 = (s3 - s0) + (t3 - t0) + (b3 - b0)
        + (berry_sched::kill_harvests(0) + berry_sched::kill_harvests(1) - hv0);
    if deferred3 == 0 {
        term_fail(b"S3", b"no-deferred-death");
    }

    // ── S4：让出舰队群杀。写者自旋约 300 微秒后 `thread_yield`、循环。这一形量两件：
    //    ① 被标的让出者照样死光、进程正常退；② 忙核上的每拍收割——副核上另有同优先级
    //    的常驻任务时，写者一让出就轮不到自己，标记那一刻它们全是 Ready、当前者不是
    //    舰队的人（四趟实测走证 `yp=` 都是 0），四枚都由 tick 的每拍小批收走。让出臂
    //    本身（正在跑的带标写者出选落空）在这一形里量不到，牙在 ktest TERMY（收尾）
    //    与 TERMH 形一（兜底层）——那两处单核手搭，不靠时序。──────────────────────
    let yp0 = berry_sched::yield_park_arms();
    let (hp4, _hv4, _hd4) = fleet_spawn("Y", 4, || {
        storm_spawn_fleet("Y", crate::user::user_termy_code(), 4, 1)
    });
    term_sleep_ms(TERM_SETTLE_MS);
    let (s0, t0, b0) = berry_sched::kill_ckpt_counts();
    let hv0 = berry_sched::kill_harvests(0) + berry_sched::kill_harvests(1);
    let rc = svc4(NR_PROCESS_TERMINATE as u64, hp4 as u64, 93, 0);
    if rc != 0 {
        term_fail(b"S4", b"terminate-rc-not-zero");
    }
    let (rc, code) = exit_code_of(hp4);
    if rc != 0 || code != 93 {
        term_fail(b"S4", b"exit-code-not-visible-on-return");
    }
    let rc = wait_terminated(hp4);
    if rc != 0 {
        term_fail(b"S4", b"no-terminated");
    }
    if !wait_pending_zero() {
        term_fail(b"S4", b"pending-not-zero");
    }
    term_sleep_ms(TERM_POLL_MS);
    let (s4, t4, b4) = berry_sched::kill_ckpt_counts();
    let deferred4 = (s4 - s0) + (t4 - t0) + (b4 - b0)
        + (berry_sched::kill_harvests(0) + berry_sched::kill_harvests(1) - hv0);
    if deferred4 == 0 {
        term_fail(b"S4", b"no-deferred-death");
    }
    // 让出臂的走证（判决行 `yp=`，只作证据）：窗内让出落空而回 park 的次数。实测恒 0——
    // 正在跑的写者被标之后先在下一拍的检查点里死，出选不落空（副核上另有常驻的可出选
    // 者）。这一臂的牙在 ktest TERMY。
    let yp = berry_sched::yield_park_arms().wrapping_sub(yp0);

    // 无归属窗槽：两核都须空——窗关必清（`try_steal_one` 的清点在放本核锁之前）。
    // 槽里留一枚陈旧指针，下一次群杀就会去标一块已经回收的盒。
    if !berry_sched::steal_transit_empty_kt() {
        term_fail(b"post", b"steal-transit-slot-not-empty");
    }

    // ── 判决行：四个计数是全程增量，只作证据（哪条消费点接过活）。──────────
    let (svc, tick, blk) = berry_sched::kill_ckpt_counts();
    let h0 = berry_sched::kill_harvests(0) - h0_base;
    let h1 = berry_sched::kill_harvests(1) - h1_base;
    let k1 = berry_sched::kill_kicks(1) - k1_base;
    // 偷取事件的全程增量：只作证据（槽的清点只在本靴发生过偷取时才被走到）。
    let st = berry_sched::lb_stats().2.wrapping_sub(st_base);
    let d1 = deferred;
    let d2 = deferred2;
    let _ = TERM_K3_SPINS.load(Relaxed);
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"\nTERM ok k=");
        berry_hal_aarch64::uart_put_dec(kpass as u64);
        berry_hal_aarch64::uart_puts(b" d1=");
        berry_hal_aarch64::uart_put_dec(d1 as u64);
        berry_hal_aarch64::uart_puts(b" d2=");
        berry_hal_aarch64::uart_put_dec(d2 as u64);
        berry_hal_aarch64::uart_puts(b" d3=");
        berry_hal_aarch64::uart_put_dec(deferred3 as u64);
        berry_hal_aarch64::uart_puts(b" d4=");
        berry_hal_aarch64::uart_put_dec(deferred4 as u64);
        berry_hal_aarch64::uart_puts(b" svc=");
        berry_hal_aarch64::uart_put_dec((svc - svc0) as u64);
        berry_hal_aarch64::uart_puts(b" tick=");
        berry_hal_aarch64::uart_put_dec((tick - tick0) as u64);
        berry_hal_aarch64::uart_puts(b" blk=");
        berry_hal_aarch64::uart_put_dec((blk - blk0) as u64);
        berry_hal_aarch64::uart_puts(b" h0=");
        berry_hal_aarch64::uart_put_dec(h0 as u64);
        berry_hal_aarch64::uart_puts(b" h1=");
        berry_hal_aarch64::uart_put_dec(h1 as u64);
        berry_hal_aarch64::uart_puts(b" k1=");
        berry_hal_aarch64::uart_put_dec(k1 as u64);
        berry_hal_aarch64::uart_puts(b" st=");
        berry_hal_aarch64::uart_put_dec(st);
        berry_hal_aarch64::uart_puts(b" k3dt=");
        berry_hal_aarch64::uart_put_dec(k3dt_ms);
        berry_hal_aarch64::uart_puts(b" yp=");
        berry_hal_aarch64::uart_put_dec(yp);
        berry_hal_aarch64::uart_puts(b" pts=");
        berry_hal_aarch64::uart_puts(&points);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    berry_sched::exit_current()
}

/// 副核高半入口（S-2b，`docs/SMP-S2实施设计草案-v1.0.md` §2.3）：secondary_entry
/// asm `.Lsmp_final` 经 `__secondary_main_ptr` 指针字 blr 进入——不归（`-> !`）。
/// `#[no_mangle]`：链接脚本 QUAD(secondary_main) 按名解析。
///
/// 起手序（每步都在 DAIF 全屏蔽窗内）：
/// 1. `daifset #0xf` 钉板——PSCI CPU_ON 出来的 DAIF 态不作假设（asm 期虽
///    未解蔽，钉死防未来 asm 改动漂移）；
/// 2. [`berry_hal_aarch64::trap::init`]：VBAR_EL1 per-CPU 复位 0——asm 期靠
///    屏蔽窗硬扛；参与环前必须重指高半 `__vectors`（enable_irq 后 CNTV →
///    exception_irq 经 VBAR 派发）；
/// 3. [`berry_hal_aarch64::gic::enable_cntv_this_core`]：本核 banked PPI27
///    使能（GICC PMR/CTLR 面 asm §3.2 ⑥ 已配）——GICD 全局面零触碰（S-1
///    纪律：副核绝不动 distributor 全局面）；SGI_RESCHEDULE banked 使能
///    同窗（S-3a——收端使能面收端自理）。
///
/// **统一探测/参与环**（两态合一；S-3a tickless park 形——子案 §9.5 步 A）：
/// gate 未置位 = park_arm 走 arm_slice 周期醒（探测态轮询，粒度 = 1 slice
/// ——park_recheck 见 gate 关即早退，置位后 ≤1 slice 内开始真派发）；gate
/// 置位 = park_recheck 承接一切派发（CNTV 醒 eret 后单路径于此——**截止
/// 驱动醒**口径），park_arm 按 SLEEPQ 最近 deadline 浅 park（到点醒 →
/// on_irq_tick expire → 回环 recheck 摘醒者）或 mask 深 park（SLEEPQ 尽空
/// 时）。自续性实证（noSGI 150s）：钉本核任务阻塞带 deadline 入 SLEEPQ →
/// arm_at 到点醒 → 自续 27 笔派发——「深 park 无 SGI 结构性饿死」对当前
/// 面不成立（CPU1 唯一客户 = 恒 deadline 阻塞的 pinned child；边界 = 无
/// 限期阻塞 + SLEEPQ 空窗时外部唤醒，留 S-3b 路由化收口）。原义务①
/// enqueue SGI 已除名（判词 → 子案 §9.5），唤醒戳随 S-3b 回归。
/// 任务尽则 block/exit/yield 切回本环（sec_park_ctx）续行。
/// wfi 真睡且全程 PSTATE.I=1（masked-wfi：GIC 线 pending 即醒，enable→wfi
/// 间到达的 IRQ 先被服务后 wfi 直睡的丢唤醒窗由此收口——Linux arm64
/// cpu_do_idle 同款；TCG 实测 wfe 立返拖垮主核吞吐——S-1 铁律）。
#[no_mangle]
pub unsafe extern "C" fn secondary_main() -> ! {
    // 在汇编中换完栈再进入 Rust；在内联 asm 中改 SP 会破坏编译器已生成的栈帧。
    let sp: usize;
    unsafe { core::arch::asm!("mov {}, sp", out(reg) sp, options(nomem, nostack, preserves_flags)) };
    let top = berry_hal_aarch64::smp::sec_stack_top();
    assert!(sp <= top && sp > top - 16384 && sp & 15 == 0, "secondary stack outside owner slot");
    // SAFETY: 特权寄存器写；副核 DAIF 窗内单线程。
    // （排障期哨兵 enter/init ok 已随 C1 复活验证回收——bring-up 窗口 =
    // UART 单写者纪律窗，副核静默是 SMP ok 完整落行的前提，勿在此窗加打印。）
    unsafe {
        core::arch::asm!("msr daifset, #0xf", options(nostack, preserves_flags));
        berry_hal_aarch64::trap::init();
        berry_hal_aarch64::uaccess::enable_pan();
        berry_hal_aarch64::gic::enable_cntv_this_core();
        // S-3a：本核 SGI_RESCHEDULE(1) banked 补使能——CPU0 init 的
        // `ICENABLER0=!0` 只禁了 CPU0 bank，但副核 bank 复位态不可假设，
        // 显式使能 + 擦历史 pending（收端纪律：使能面收端自理）。
        berry_hal_aarch64::gic::enable_sgi_this_core(
            berry_hal_aarch64::gic::SGI_RESCHEDULE,
        );
        // TLB shootdown 接收端与重调度接收端必须同时就绪。
        berry_hal_aarch64::gic::enable_sgi_this_core(
            berry_hal_aarch64::gic::SGI_TLB_SHOOTDOWN,
        );
        // 使能和清旧 pending 完成后才发布，主核观察到 HB2 才允许投递首次 SGI。
        core::arch::asm!("dsb sy", "isb", options(nostack, preserves_flags));
        // HB2 只说明中断接收端已就绪。未经主核最终许可，不进入探针或调度环。
        berry_hal_aarch64::smp::secondary_ready();
    }
    // REAPSMP 探针挂环（键开时）：把 CPU0 在 boot 屏蔽窗里造好的忙任务挂进本核环，park 环顶第一次 park_recheck 即把它派发到 CPU1 上。
    // rq_insert_kt 的头注写的是 ktest 单核窗——此处的语境逐条满足它的契约。IRQ 屏蔽：上方 daifset #0xf 的窗未开，本核 tick 打不进来。地址稳定且不在任何环上：盒由 CPU0 以 Box::leak 所出，链接字段出生为 None，从未入队。同核串行：环结构只经 RQ1 锁窗改写，本窗持锁即与一切入队者（CPU0 经 place() 改道入本环、唤醒入环）串行；CURRENT 为空，持锁位记账空转，走物理取放。此刻 CPU0 仍在 boot 屏蔽窗里不调度（enable_irq 在 rust_main 尾），bring-up 之前的 spawn 经 place() 全落 CPU0 的环（参与门关着时 place() 恒返 0）。
    // 入环不走 class 的 enqueue：vruntime 与 vdeadline 保持出生值 0——出选先比带（忙任务优先级 5 高于用户任务），这两个带内排序键不决定它的出选；四件账本由 link_back 照常入账。
    // RQ1 锁取 try 形、循环到得手：对核只在 place() 改道入本环时短暂持它，得手即入环。
    if REAPSMP_ON.load(core::sync::atomic::Ordering::Acquire) {
        let busy = REAPSMP_BUSY.swap(core::ptr::null_mut(), core::sync::atomic::Ordering::AcqRel);
        if !busy.is_null() {
            loop {
                if let Some(phys) = berry_sched::try_rq_lock() {
                    // SAFETY: busy 是 CPU0 以 Box::leak 所出的常驻任务盒——地址稳定、独占持有（唯一别名刚被 swap 取走）、不在任何环上；本核 IRQ 屏蔽窗内持 RQ1 锁。
                    unsafe { berry_sched::rq_insert_kt(&mut *busy) };
                    berry_sched::try_rq_unlock(phys);
                    break;
                }
            }
        }
    }
    loop {
        // 相 9 TLDUEL：对飞验证臂的副核入场点（park 环每 pass 固定位——此刻
        // PSTATE.I=1、零锁持有：park_recheck 结构窗已闭或尚未开）。令牌消费
        // 即清，防每 pass 重入；门未开时恒 false，生产面只多一次 Acquire 读。
        if TLDUEL_REQ.load(core::sync::atomic::Ordering::Acquire) {
            TLDUEL_REQ.store(false, core::sync::atomic::Ordering::Relaxed);
            tlduel_sec_half();
        }
        // S-3a tickless park 环（子案 §9.5 步 A）：派发收敛到 park_recheck
        //（CNTV 醒 eret 后到这——截止驱动醒口径）；武装策略按 gate 两态。
        // SAFETY: PSTATE.I=1（起手 DAIF 窗 / 上轮 disable_irq）；klock 自管。
        unsafe { berry_sched::park_recheck() };
        // PAR 清钉（tickless 伴生洞收口）：深 park 窗无 tick 采样，last_task
        // 若滞留上一个 EL0 任务指针，CPU0 侧 witness 会误置假并行见证——
        // wfi 前清（本核块独占写、无跨核读：par_sample 的 cpu==0 分支才读
        // 对岸，免锁）。
        berry_hal_aarch64::smp::par_sample(0, false);
        // 本次 park 的预测空闲时长（喂 TEO 空闲态选择，切片 13）：par 开 = 到最近截止
        //（无截止 → mask、u64::MAX）；par 未开 = 刚武装的退避 slice·2^n。
        let expected_ns = if berry_hal_aarch64::smp::par_enabled() {
            match berry_sched::nearest_deadline_park() {
                // SAFETY: 本核 CVAL 编程到 SLEEPQ 最近 deadline（绝对截止，
                // 过期即醒由回环 expire 承接）；屏蔽窗内。
                Some(d) => unsafe {
                    berry_hal_aarch64::timer::arm_at(d);
                    berry_hal_aarch64::timer::ticks_to_ns(d.saturating_sub(berry_hal_aarch64::timer::cntvct()))
                },
                // SAFETY: 写 CNTV 系统寄存器（CVAL=u64::MAX + CTL 置 IMASK=1）——深 park，SLEEPQ 尽空无醒源，倒计仍
                // 跑；后续就绪的钉本核任务暂由 S-3b 路由化前的边界注收口，
                // 详函数头自续性实证段）。
                None => {
                    unsafe { berry_hal_aarch64::timer::mask() };
                    u64::MAX
                }
            }
        } else if berry_sched::park_arm_probe_timer() {
            // par 未开（bringup 后、PAR gate 前）：`park_recheck` 在 par 未开时早退，
            // 退避武装走 sched 的 `park_arm_probe_timer`（同一套连续空闲指数退避，
            // 100→800 ms；此前这里 `arm_slice()` 每 100 ms 一跳）。
            berry_sched::park_idle_streak_ns()
        } else {
            // 定时器未 init 时兜底。
            // SAFETY: 本核 CVAL 重臂；DAIF 屏蔽窗内。
            unsafe { berry_hal_aarch64::timer::arm_slice() };
            berry_hal_aarch64::timer::ticks_to_ns(berry_hal_aarch64::timer::slice_cycles())
        };
        // masked-wfi（丢唤醒窗收口）：wfi 全程 PSTATE.I=1——若先 enable 再
        // wfi，enable→wfi 间到达的 IRQ 会被先服务（pending 位消费掉）后 wfi
        // 直睡 = 丢唤醒；屏蔽态 wfi 由 GIC 线 pending 唤醒，醒后 enable_irq
        // 即取该中断（无 pending 则直落 disable，窗微无害）——三步闭环。
        // S-5a：park 入口计数（本核块独占写；TPIDR 未挂的防御窗内早退）。
        berry_hal_aarch64::smp::note_park_cpu();
        // 切片 13：副核与 BSP 同一套 TEO 空闲态选择（此前写死 idle_wait(0)，800 ms
        // 的退避窗也只进最浅的 wfi）。深度由预测时长 + idle_lat 约束 + SMT 兄弟空闲钳制。
        let depth = berry_sched::park_idle_depth(expected_ns);
        let before_vct = berry_hal_aarch64::timer::cntvct();
        // SAFETY: 副核独占 park 槽，IRQ 保持屏蔽直到 WFI 返回并结账。
        let after_vct = unsafe { berry_sched::util::idle_wait(depth) };
        let measured_ns = berry_hal_aarch64::timer::ticks_to_ns(after_vct.saturating_sub(before_vct));
        let non_timer_irq = expected_ns == u64::MAX || measured_ns < expected_ns / 2;
        berry_sched::park_idle_wake(measured_ns, expected_ns, non_timer_irq);
        berry_hal_aarch64::enable_irq();
        berry_hal_aarch64::disable_irq();
    }
}

/// S-2b 副核参与金丝雀探针（`docs/SMP-S2实施设计草案-v1.0.md` §5.3，soakmon
/// envelope 变体）：每 2s 超时醒一次读 PAR 读数——`PAR ok c0=<n> c1=<n>` =
/// 「两核各自跑过 ≥2 个 EL0 用户任务 tick + 存在某一 tick 两核同时在跑
/// **不同** EL0 任务」（witness 粘性位，par_sample 在 on_irq_tick 锁窗内
/// 采样）→ 副核参与（E0「内核串行/用户并行」）的活跃证。
///
/// - 预算 = 120 轮 × 2s = 240s：条件满足即提前打点退出（典型路径远早于
///   预算尾——rootfs 相用户进程持续 churn 期间两核并发 EL0 是常态）；轮尽
///   仍不满足 = 打 `PAR absent c0=<n> c1=<n> w=<w>` 诚实缺证行后安静退出
///   （**不是破损证明**：裸相 EL0 用户进程一次性短命、耗尽后无 churn，
///   结构性不达条件——absent 是合法态。`PAR ok` 的机器断言归 smoke-smp
///   扩相（rootfs 相用户 churn 充足，破损时 ok 缺失 = harness FAIL loud）；
///   断言/panic 形态在此被明令禁止：裸相长跑（run-smp 交互/soak 类）跑过
///   预算即炸 = 时序竞速型假阴性（「标记不得建立在竞速上」纪律）。
/// - 醒因恒 Timeout（哑 Event 表私有、永不置位；非 Timeout = 跨表 wake 面
///   破损 bug 路径）。
/// - 包络纪律（soakmon 同款 F33）：klock_enter → block → 醒因断言 + 读数 +
///   整行打印（with_print_lock 拼行 G43）→ klock_exit。读数在锁窗内
///   （par_sample 写面同在 tick 锁窗——单写者序不赌跨核可见性时机）。
/// - 打点后 exit_current 退出（探针非常驻——与 soakmon 的差异：PAR 是一次性
///   验收断言，不是活性心跳；表/Event 泄漏同款有意）。
extern "C" fn task_par_probe(arg: usize) -> ! {
    use berry_hal_aarch64::smp::par_readout;
    use berry_sched::WakeReason;
    let period = 2 * berry_hal_aarch64::timer::cntfrq();
    let t0 = berry_hal_aarch64::timer::cntvct();
    let mut n: u64 = 0;
    loop {
        n += 1;
        let deadline = t0 + n * period;
        berry_hal_aarch64::kern_lock::klock_enter();
        let r = berry_sched::block_current(arg, PAR_EV_BIT, deadline);
        assert!(r == WakeReason::Timeout,
                "par_probe: 醒因非 Timeout（哑 Event 永不置位——跨表 wake 面破损）");
        let (c0, c1, witness, t0, t1) = par_readout();
        let (pre0, pre1, d1) = berry_hal_aarch64::smp::diag_readout();
        if n == 1 {
            // 早期诊断行（2s 档即出）：t1==0 = 副核 tick 链路死（对照 sS2b
            // 哨兵定位分段）；t1>0 && c1==0 = tick 活但派发/出选面问题。
            berry_hal_aarch64::kern_lock::with_print_lock(|| {
                berry_hal_aarch64::uart_puts(b"PAR diag t0=");
                berry_hal_aarch64::uart_put_dec(t0);
                berry_hal_aarch64::uart_puts(b" t1=");
                berry_hal_aarch64::uart_put_dec(t1);
                berry_hal_aarch64::uart_puts(b"\n");
            });
        }
        if witness != 0 && c0 >= 2 && c1 >= 2 {
            berry_hal_aarch64::kern_lock::with_print_lock(|| {
                berry_hal_aarch64::uart_puts(b"PAR ok c0=");
                berry_hal_aarch64::uart_put_dec(c0);
                berry_hal_aarch64::uart_puts(b" c1=");
                berry_hal_aarch64::uart_put_dec(c1);
                // F0-3 观测字段（诊断尾，格式冻结面之后追加——不进 harness 消费）。
                tlbshoot_obs_fields();
                berry_hal_aarch64::uart_puts(b"\n");
            });
            berry_hal_aarch64::kern_lock::klock_exit();
            berry_sched::exit_current();
        }
        if n >= 120 {
            // 预算尽诚实缺证（见任务注：裸相结构性不达条件 = 合法 absent，
            // 非 FAIL；ok 断言归扩相 harness）。
            berry_hal_aarch64::kern_lock::with_print_lock(|| {
                berry_hal_aarch64::uart_puts(b"PAR absent c0=");
                berry_hal_aarch64::uart_put_dec(c0);
                berry_hal_aarch64::uart_puts(b" c1=");
                berry_hal_aarch64::uart_put_dec(c1);
                berry_hal_aarch64::uart_puts(b" w=");
                berry_hal_aarch64::uart_put_dec(witness);
                berry_hal_aarch64::uart_puts(b" t0=");
                berry_hal_aarch64::uart_put_dec(t0);
                berry_hal_aarch64::uart_puts(b" t1=");
                berry_hal_aarch64::uart_put_dec(t1);
                // S-2b 排障期诊断尾（格式冻结面之后追加，不进 harness 消费）：
                // pre0/pre1 = klock 前 tick 入口计数（pre1>t1 = 卡锁；同冻 =
                // CNTV/IRQ 链死）；d1 = 副核 park 派发计数。
                berry_hal_aarch64::uart_puts(b" pre0=");
                berry_hal_aarch64::uart_put_dec(pre0);
                berry_hal_aarch64::uart_puts(b" pre1=");
                berry_hal_aarch64::uart_put_dec(pre1);
                berry_hal_aarch64::uart_puts(b" d1=");
                berry_hal_aarch64::uart_put_dec(d1);
                // F0-3 观测字段（诊断尾，同上——` d1=` 解析面之后追加）。
                // 判读：相 2 上 `self=` 两数之和 ≥1 = 自解在自然负载下触发过；
                // `duel=` 两数之和 ≥1 = 真对飞（双等）；两和皆 0 ≠ 接线坏，
                // 只证明该 boot 没遇到对飞。
                tlbshoot_obs_fields();
                berry_hal_aarch64::uart_puts(b"\n");
            });
            berry_hal_aarch64::kern_lock::klock_exit();
            berry_sched::exit_current();
        }
        berry_hal_aarch64::kern_lock::klock_exit();
    }
}

// ---- S-3b b-2：LB 金丝雀（子案 §9.6 义务③④⑤；boot 门控块见 main 尾段）----

/// LB gate 的 fw_cfg 具名项名（门控键——smoke-smp 相 3 专递
/// `-fw_cfg name=opt/berry/lb,string=1`；RT/SOAK_PROBE_NAME 同款「两侧对读
/// 维护」纪律）。
const LB_PROBE_NAME: &str = "opt/berry/lb";

/// ASID 回卷 gate 的 fw_cfg 具名项名（S-4 4-3 门控键——smoke-smp 相 4 专递
/// `-fw_cfg name=opt/berry/asidroll,string=1`；LB_PROBE_NAME 同款「两侧对读
/// 维护」纪律）。
const ASIDROLL_PROBE_NAME: &str = "opt/berry/asidroll";

/// S-4 4-4 TLB shootdown canary 压测门控名（smoke-smp 相 5 专递：
/// `-fw_cfg name=opt/berry/tlbs,string=1`；ASIDROLL 同款「两侧对读维护」
/// 纪律——tools/smoke-smp.sh 相 5 段与本常量对读）。
const TLBS_PROBE_NAME: &str = "opt/berry/tlbs";

/// LB 子进程数（蓝图 N=4）：LB_PROCS 槽位、`LB ok` 行 n= 字面、smoke 相 3
/// 的 n==4 断言三面钉同值——改此须三处同步。
const LB_CHILD_N: usize = 4;

/// TLB canary 写者线程数（S-4 4-4，lb 4-burst 同构）。
const TLBS_WRITER_N: usize = 4;

/// TLB canary 每轮参与者总数 = root（家核）+ `TLBS_WRITER_N` 写者。双轮
/// （decommit/Drop）毕 `TLBS ok n=` 行 n = 2 × 本值 = 10，与 smoke 相 5
/// n==10 断言三面钉同值——改此须三处同步。
const TLBS_PARTICIPANTS: usize = 1 + TLBS_WRITER_N;
/// TLBS 诊断：本轮 root Thread handle（fleet 装配期单写；收割失败时 poll
/// TERMINATED 区分「root 未跑」与「root 已写成功 = CPU0 stale TLB」）。
static TLBS_ROOT_H: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// S-5b 相 6 ALLOC churn 压测门控名（smoke-smp 相 6 专递：
/// `-fw_cfg name=opt/berry/alloc,string=1`；lb/asidroll/tlbs 同款「两侧
/// 对读维护」纪律——tools/smoke-smp.sh 相 6 段与本常量对读）。
const ALLOC_PROBE_NAME: &str = "opt/berry/alloc";

/// S-5b 相 7 HT 风暴压测门控名（smoke-smp 相 7 专递：
/// `-fw_cfg name=opt/berry/ht,string=1`；ALLOC 同款「两侧对读维护」纪律）。
const HT_PROBE_NAME: &str = "opt/berry/ht";

/// storm fleet 写者线程数（S-5b 相 6/7 同构：root 家核 + N 写者
/// spread=true，落核交给放置启发式——lb 4-burst 同构；PP 与 soakload 的调用在
/// 舰队放置目标窗口内，写者恒落对核）。
pub(crate) const STORM_WRITER_N: usize = 4;

/// storm 每轮参与者总数 = root + `STORM_WRITER_N`（水位/终账分母）。
const STORM_PARTICIPANTS: usize = 1 + STORM_WRITER_N;

/// storm 每参与者 churn 轮数。`ALLOC ok n=`/`HT ok n=` 行 n =
/// `STORM_ROUNDS` × `STORM_PARTICIPANTS` = 320，与模板 asm movz #64
/// （user.rs `__user_allocst`/`__user_htst`）、smoke 相 6/7 n==320 断言
/// 三面钉同值——改此须三处同步。
const STORM_ROUNDS: usize = 64;

/// storm 窗口偏移（模板 asm 立即数三面钉同值——见 user.rs 模板头注）：
/// 0x40 churn 出参 handle / 0x80 err 计数 / 0x90 完成轮数 / 0xC0
/// vmo_write 源。
const STORM_WIN_ERR: usize = 0x80;
const STORM_WIN_DONE: usize = 0x90;
const STORM_WIN_READY: usize = 0x98; // 相 7 二次放行形：就绪位（0x90 槽 8B 域外）

/// S-5c 相 8 PP ping-pong 压测门控名（smoke-smp 相 8 专递：
/// `-fw_cfg name=opt/berry/pp,string=1`；ALLOC/HT 同款「两侧对读维护」
/// 纪律——tools/smoke-smp.sh 相 8 段与本常量对读）。
const PP_PROBE_NAME: &str = "opt/berry/pp";

/// 相 9 TLDUEL 对飞自解确定性验证门控名（smoke-smp 相 9 专递：
/// `-fw_cfg name=opt/berry/tlbduel,string=1`；ALLOC/HT/PP 同款「两侧对读
/// 维护」纪律——tools/smoke-smp.sh 相 9 段与本常量对读）。
const TLDUEL_PROBE_NAME: &str = "opt/berry/tlbduel";

/// 相 10 PTCHURN 门控名（smoke-smp 相 10 专递：
/// `-fw_cfg name=opt/berry/ptchurn,string=1`；同款「两侧对读维护」纪律——
/// tools/smoke-smp.sh 相 10 段与本常量对读）。
const PTCHURN_PROBE_NAME: &str = "opt/berry/ptchurn";

/// PP 交替轮数（单进程双线程各计 N）。`PP ok a= b=` 行 = 各自 N=320，
/// 与模板 asm movz #0x140（user.rs `__user_pp`）、smoke 相 8 a==b==320
/// 断言三面钉同值——改此须三处同步。
const PP_ROUNDS: usize = 320;

/// S-5d soakload 满载载荷门控名（tools/soak-smp.sh 专递：
/// `-fw_cfg name=opt/berry/soakload,string=1`；ALLOC/HT/PP 同款「两侧
/// 对读维护」纪律——tools/soak-smp.sh 门控段与本常量对读）。
const SOAKLOAD_PROBE_NAME: &str = "opt/berry/soakload";

/// soakload 写者数（钉到对核互抢轮转——宿主 sw1 严格递除断言的物理
/// 来源：单写者恒 Running 无抢占对象 → sw1 冻结；两写者 tick 轮转 ≈10Hz）。
/// root（家核）另计 = 舰队共 1+N。满载谓词：写者恒 Runnable → CPU1 不
/// idle → park1 停增；任一写者死 → CPU1 idle park 环 ≈10Hz 刷穿宿主帽。
const SOAKLOAD_WRITER_N: usize = 2;

/// LB 计算线程 Thread ObjRef 地址表（per-child 归因判别面，义务③ 9.2 裁决二）：
/// lb_master 造线程时写入（thread_create 后、thread_start 前——thread_key
/// 值在 create 即定）；sched 侧 tick 采样经 `set_lb_match` 注入的 [`lb_match`]
/// 读表比对 `cur.thread_key`。归因键选 thread_key（Thread ObjRef 地址）而非
/// 裸 Task 指针：svc 链不透出任务指针，而 handle→ObjRef 内核直取（get_raw）
/// 在同 crate 面内；thread_key 在任务全生命周期恒定（F-E1 前移写点），无
/// ABA 面。进程 root（spread=false 家核自旋，仅为保进程 Alive）为 Process
/// 键，天然不入集——归因只记 4 计算线程。
/// Relaxed：写点在 lb_master 语境（klock 窗内直调写）、读点在 tick 锁窗
/// ——锁序传递可见性，计数纯归因无跨核序角色。
static LB_PROCS: [core::sync::atomic::AtomicUsize; 4] = [
    core::sync::atomic::AtomicUsize::new(0),
    core::sync::atomic::AtomicUsize::new(0),
    core::sync::atomic::AtomicUsize::new(0),
    core::sync::atomic::AtomicUsize::new(0),
];

/// LB 线程判别（sched 侧注入回调体）：thread_key ∈ LB_PROCS 即 LB 计算线程。
fn lb_match(key: usize) -> bool {
    LB_PROCS
        .iter()
        .any(|p| p.load(core::sync::atomic::Ordering::Relaxed) == key)
}

/// lb_master（S-3b b-2 LB 金丝雀主驱动，prio 8，私有表 A45）：fw_cfg lb
/// gate + smp_active 双门控 spawn（boot 块）。真 svc 驱动链（EL1 同权 A14
/// + waker2/ai_demo `svc4`/`svc6` 先例）造 **单进程五任务**：root 经
/// process_start（spread=false 恒家核）+ 4 计算线程经 thread_start
/// （spread=true，place K=2 深度失衡路由）→ wait_many（0x05，WAIT_ANY
/// 哨兵）挂 4 个 Thread 的 `SIGNAL_TERMINATED` 收割 → klock 包络内 Δ 采样
/// 打 `LB ok c0=Δ c1=Δ st1=Δ n=4`。机制语义（蓝图钉板）：
///
/// - **spread 混形 = 对齐已修订蓝图**（裁决二 + F-A1 修订 + place 终裁）：
///   「4 子结构性全落 rq0、偷取是唯一路径」旧叙事已被 F-A1 修订明文废除
///   （两环等长起算时 K=2 算术与「全落 rq0」互斥；两环倒挂时另说，见下），
///   断言与路由形态**解耦**——直接路由与
///   偷取**同格合格**。首版实现误钉 process_start（spread=false），run7
///   （rootfs 形态）/run8（bare 验收形态）双实证：单发 FIFO 头偷取在常驻
///   矩阵噪声下**结构性到不了子**（st1=1 偷走最老常驻者后迁移粘性占用
///   CPU1，rq1 永不清空、探测停摆——c1=0 恒红，非竞速）。改 thread_start
///   后两环常态（本核更长）下 4-burst 的第 3 个线程经 K=2 判据直路 rq1 +
///   SGI 醒 park_recheck 派发（K=2 读两环长度，不是保底——两环倒挂时整批
///   留本核，雷册 §A177）
///   ——c1 见证「子任务在副核跑」的 G2 均衡性质本身；偷取（F-E2 过滤
///   `ttbr0!=0` 含线程）仍是第二路径，st1 留诊断（裁决二降格）。
/// - **计算线程 = spread 正典类**（place 终裁：thread_start 同进程计算
///   线程 spread=true，并行收益面；服务根留家核）。root 同模板自旋仅保
///   进程 Alive+started（thread_start 前置门），退场与线程同代——归因面
///   用 thread_key 天然排除 root（Process 键），零污染。
/// - **svc 链全真**（非直调 handler）：0x31 process_create → 0x11
///   vmo_create → 0x12 vmo_commit → 0x15 vmo_write（灌 [`user::user_lb_code`]
///   模板）→ 0x16 vmar_map（**0x31 后 0x32/0x35 前**，F-A16）→ 0x34
///   thread_create ×5 → 0x32 process_start（root）→ 0x35 thread_start ×4。
///   五任务共享单页映像：entry 0x1000（模板 ~9 指令 + svc 0x36 thread_exit
///   出口——**单进程生死线**：0x33 会连杀同进程兄弟线程，0x36 仅退自身 +
///   join 唤醒，谁先转完谁先汇报；自旋不压栈）+ 栈带 256B/线程自页顶向下
///   排（root 0x2000、t0-t3 递减 0x100——sp 16 对齐）。
/// - **收割帽分层**（义务⑤帽序③）：guest 侧 wait_many deadline 90s（子
///   8s 名义 × TCG 半速 ≈16s 墙钟；K=2 路由常态两核分流 ≤3×16s，全落
///   单核最坏 5×16s=80s + 余量）与 harness DEADLINE_LB=240 禁打平竞速；
///   -ETIMEDOUT = assert FAIL loud（子未按帽完成 = 调度面破损,不是
///   「可容噪声」）。
/// - **Δ 采样**（F-A8）：首线程入队前 / 末线程收割后两快照,klock 包络内
///   直调 [`berry_sched::lb_stats`]（kernel→sched 直调,锁窗序保证原子性）。
/// - 表/对象生命周期：lb_master pinned==0 退出直通**不 drain** 私有表
///   （A45 有意泄漏,par/rt/soak 同款）;子 VMO 的 -EBUSY 收割面
///   （A18/A74）不触发（无 close 动作——悬空 PTE 防线的 close 拒绝面
///   与本链无交）。
extern "C" fn task_lb_master(arg: usize) -> ! {
    use crate::abi_gen::{
        NR_CLOCK_READ, NR_OBJECT_WAIT_MANY, NR_PROCESS_CREATE, NR_PROCESS_START,
        NR_THREAD_CREATE, NR_THREAD_START, NR_VMAR_MAP, NR_VMO_COMMIT, NR_VMO_CREATE,
        NR_VMO_WRITE,
    };
    use crate::abi_gen::SIGNAL_TERMINATED;
    use crate::handle::ObjType;
    // SAFETY: ht_lb 由 boot Box::leak 常驻（活过本任务全程）。
    let ht: &'static mut crate::handle::HandleTable =
        unsafe { &mut *(arg as *mut crate::handle::HandleTable) };
    // Δ 基线（F-A8 采样点一：首线程入队前）。
    berry_hal_aarch64::kern_lock::klock_enter();
    let (b0, b1, bs) = berry_sched::lb_stats();
    berry_hal_aarch64::kern_lock::klock_exit();
    let code = crate::user::user_lb_code();
    // 收割对象 = 4 计算线程句柄；root 句柄单槽（不收割——保 Alive 用）。
    let mut hths = [0u32; LB_CHILD_N];
    // 出参/入出参槽（本任务内核栈——svc el1 分支直拷先例 waker2/ai_demo）。
    let (mut hp, mut hv, mut hvmo, mut hth_root) = (0u32, 0u32, 0u32, 0u32);
    let mut vaddr: u64;
    // svc4/svc6 是安全封装（同步异常、槽为私有栈变量——el1 直拷先例
    // waker2/ai_demo 同款零外层 unsafe）。
    // 0x31：process_create(job=0, options=0, *p, *v)——单进程（4 计算线程
    // 共享同一地址空间/代码页；svc4 裁 4 参,svc6 裁 6 参）。
    assert_eq!(
        svc6(
            NR_PROCESS_CREATE as u64, 0, 0,
            core::ptr::addr_of_mut!(hp) as u64,
            core::ptr::addr_of_mut!(hv) as u64, 0, 0,
        ),
        0,
        "lb: process_create"
    );
    // 0x11：vmo_create(size=1 页, options=0, *out)。
    assert_eq!(
        svc4(
            NR_VMO_CREATE as u64, 0x1000, 0,
            core::ptr::addr_of_mut!(hvmo) as u64,
        ),
        0,
        "lb: vmo_create"
    );
    // 0x12：vmo_commit(h, off=0, len=1 页)。
    assert_eq!(svc4(NR_VMO_COMMIT as u64, hvmo as u64, 0, 0x1000), 0,
               "lb: vmo_commit");
    // 0x15：vmo_write(h, buf=模板 rodata, off=0, len)——4 参 svc6 裁。
    assert_eq!(
        svc6(
            NR_VMO_WRITE as u64, hvmo as u64, code.as_ptr() as u64, 0,
            code.len() as u64, 0, 0,
        ),
        0,
        "lb: vmo_write"
    );
    // 0x16：vmar_map(vmar, vmo, off=0, *vaddr, len, rights=R|W)——in-out 槽
    // 先进请求 VA（F-A16：0x31 后 0x32/0x35 前补映射）。
    vaddr = crate::user::USER_CODE_VA as u64;
    assert_eq!(
        svc6(
            NR_VMAR_MAP as u64, hv as u64, hvmo as u64, 0,
            core::ptr::addr_of_mut!(vaddr) as u64, 0x1000,
            (crate::abi_gen::RIGHT_READ | crate::abi_gen::RIGHT_WRITE) as u64,
        ),
        0,
        "lb: vmar_map"
    );
    assert_eq!(vaddr as usize, crate::user::USER_CODE_VA,
               "lb: vmar_map 实际 VA 偏离请求（分配器改道?）");
    // root：0x34 thread_create + 0x32 process_start（spread=false 恒家核——
    // 同模板自旋保进程 Alive+started（thread_start 前置门），归因面
    // thread_key 排除）。sp=0x2000（页顶栈带第一格）。
    assert_eq!(
        svc4(
            NR_THREAD_CREATE as u64, hp as u64, 0,
            core::ptr::addr_of_mut!(hth_root) as u64,
        ),
        0,
        "lb: thread_create[root]"
    );
    assert_eq!(
        svc6(
            NR_PROCESS_START as u64, hp as u64, hth_root as u64,
            crate::user::USER_CODE_VA as u64, 0x2000, 0, 0,
        ),
        0,
        "lb: process_start[root]"
    );
    // 4 计算线程：0x34 thread_create + 0x35 thread_start(th, entry, sp,
    // arg=0——svc6 显式清尾参)。thread_start → spread=true → place 的 K=2
    // 深度失衡路由（两环常态下第 3 个线程直路 rq1 + SGI 醒 park 环；K=2 读两环
    // 长度，不是保底——见 `task_lb_master` 头注）。
    // 栈带自页顶向下 256B/线程（自旋不压栈——纯隔离垫；sp 16 对齐）。
    for i in 0..LB_CHILD_N {
        assert_eq!(
            svc4(
                NR_THREAD_CREATE as u64, hp as u64, 0,
                core::ptr::addr_of_mut!(hths[i]) as u64,
            ),
            0,
            "lb: thread_create[{}]",
            i
        );
        // 归因登记（create 后、start 前——thread_key 值 create 即定；
        // 内核直调 get_raw 须自持 klock：svc 返回时 SVC 主体已放锁）。
        berry_hal_aarch64::kern_lock::klock_enter();
        // SAFETY: hths[i] 刚由 thread_create 插入本表;类型/权利由 get_raw 门控。
        let (thr, _) = ht
            .get_raw(hths[i], ObjType::Thread, 0)
            .expect("lb: 取 Thread ObjRef");
        LB_PROCS[i].store(thr.as_ptr() as usize, core::sync::atomic::Ordering::Relaxed);
        berry_hal_aarch64::kern_lock::klock_exit();
        let sp = 0x2000 - (i as u64 + 1) * 0x100; // 0x1F00/0x1E00/0x1D00/0x1C00
        assert_eq!(
            svc6(
                NR_THREAD_START as u64, hths[i] as u64,
                crate::user::USER_CODE_VA as u64, sp, 0, 0, 0,
            ),
            0,
            "lb: thread_start[{}]",
            i
        );
    }
    // 收割（wait_many 派生位——A45 表形状钉板件）：WAIT_ANY 哨兵睡,计算线程
    // 退出置 th.exited → signal_state 出 TERMINATED + wake_matching 命中唤醒
    // → sys 面重验循环定夺命中项;逐次 swap-remove 至 4 尽（Thread 句柄收割
    // = T-1 join 面,root 不在集——spread=false 自旋永真 Alive）。deadline =
    // now + 90s（guest 收割帽,义务⑤帽序③）。SIGNAL_TERMINATED 是 Exited
    // 永真位——已收割项若再入集会即时假命中,swap-remove 保证活跃集单调收缩。
    let mut now: u64 = 0;
    let pnow = core::ptr::addr_of_mut!(now) as u64;
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "lb: clock_read");
    let deadline = now + 90 * 1_000_000_000;
    let mut hs = hths;
    let sigs = [SIGNAL_TERMINATED as u64; LB_CHILD_N];
    let (mut idx, mut obs) = (0u64, 0u64);
    let mut n = LB_CHILD_N;
    while n > 0 {
        // 两数组/两出参槽均私有栈（svc 安全封装同上）。
        assert_eq!(
            svc6(
                NR_OBJECT_WAIT_MANY as u64,
                hs.as_ptr() as u64,
                sigs.as_ptr() as u64,
                n as u64,
                deadline,
                core::ptr::addr_of_mut!(idx) as u64,
                core::ptr::addr_of_mut!(obs) as u64,
            ),
            0,
            "lb: wait_many 收割（剩 {} 个子未按 90s 帽退出——调度面破损）",
            n
        );
        assert!((idx as usize) < n, "lb: wait_many idx 越界（{}≥{}）", idx, n);
        hs[idx as usize] = hs[n - 1];
        n -= 1;
    }
    // Δ 终值（F-A8 采样点二：末子收割后）+ 汇总行（G43 拼行）。
    berry_hal_aarch64::kern_lock::klock_enter();
    let (e0, e1, es) = berry_sched::lb_stats();
    berry_hal_aarch64::kern_lock::klock_exit();
    let (d0, d1, ds) = (e0 - b0, e1 - b1, es - bs);
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"LB ok c0=");
        berry_hal_aarch64::uart_put_dec(d0);
        berry_hal_aarch64::uart_puts(b" c1=");
        berry_hal_aarch64::uart_put_dec(d1);
        berry_hal_aarch64::uart_puts(b" st1=");
        berry_hal_aarch64::uart_put_dec(ds);
        berry_hal_aarch64::uart_puts(b" n=");
        berry_hal_aarch64::uart_put_dec(LB_CHILD_N as u64);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    berry_sched::exit_current()
}

// ---- 审计刀 K1/K2：entrychk 门控探针（boot 门控块见 main 尾段）----

/// entrychk gate 的 fw_cfg 具名项名（K1 崩溃退出码 / K2 入口寄存器的 EL0
/// 真路径验收门；LB_PROBE_NAME 同款「两侧对读维护」纪律——tools/fwcfg-keys.toml
/// 在册）。在位才 spawn [`task_entrychk`]，缺席 = run/smoke 零输出零扰动，
/// EFI 路天然缺席。**必须与 `opt/berry/demo-face=off` 同靴**：样本一会多杀
/// 一个 EL0 任务（计入 user_kills），demo-face 在时 G1.5 watchdog 的杀数
/// 断言（kills > 1 即 panic）必停机。
const ENTRYCHK_PROBE_NAME: &str = "opt/berry/entrychk";

/// K1 样本入口 VA：未映射（process_create 出生的地址空间只有 vDSO 一页），
/// 首条取指即 I-abort(lower) → `user_fault_exit`。
const ENTRYCHK_FAULT_ENTRY: u64 = 0x4000_0000;

/// K2 样本几何（与 user.rs `__user_regchk` 模板三面钉）：两页 VMO 映到
/// [0x1000, 0x3000)（页 0 代码、页 1 栈兼暂存），sp0 = 映射顶；暂存区
/// [`ENTRYCHK_REG_SAVED_LEN`] 字节 = 20 个寄存器原值（下标 = 寄存器号，x30
/// 记 19）落在栈顶之下 ↔ VMO 偏移 [`ENTRYCHK_REG_SAVED_OFF`]。
const ENTRYCHK_REG_ENTRY: u64 = 0x1000;
const ENTRYCHK_REG_SP: u64 = 0x3000;
const ENTRYCHK_REG_SAVED_OFF: usize = 0x1F60;
const ENTRYCHK_REG_SAVED_LEN: usize = 0xA0;

/// K5 读样本的回传位（与模板第二笔三面钉）：vDSO 页头（magic 与 CNTFRQ
/// 共 16 字节）经 vmo_write 写进 VMO 页 0 代码之后的空白段。
const ENTRYCHK_VDSO_OFF: usize = 0x100;
const ENTRYCHK_VDSO_LEN: usize = 16;

/// 等子进程 TERMINATED 的帽（guest 侧 ns）：两样本各一次——TCG 半速 +
/// 常驻 prio 0 轮转余量；超帽即断言 panic（fail loud）。
const ENTRYCHK_WAIT_NS: u64 = 60 * 1_000_000_000;

/// entrychk 私助：等进程 TERMINATED 并读回退出码（u32 原值，调用方按 i32
/// 解释）。wait 不需权利位；帽 = now + [`ENTRYCHK_WAIT_NS`]，超帽/错路即
/// 断言 panic。
fn entrychk_reap(hp: u32, tag: &str) -> u32 {
    use crate::abi_gen::{NR_CLOCK_READ, NR_OBJECT_WAIT_ONE, NR_PROCESS_GET_EXIT_CODE,
                         SIGNAL_TERMINATED};
    let (mut now, mut obs, mut code) = (0u64, 0u64, 0u32);
    assert_eq!(
        svc4(NR_CLOCK_READ as u64, 0, core::ptr::addr_of_mut!(now) as u64, 0),
        0,
        "entrychk: {tag} clock_read"
    );
    assert_eq!(
        svc6(
            NR_OBJECT_WAIT_ONE as u64, hp as u64, SIGNAL_TERMINATED,
            now + ENTRYCHK_WAIT_NS, core::ptr::addr_of_mut!(obs) as u64, 0, 0,
        ),
        0,
        "entrychk: {tag} wait TERMINATED（60s 帽内未退出——样本未被调度或杀链/退出链断）"
    );
    assert!(
        obs & SIGNAL_TERMINATED != 0,
        "entrychk: {tag} wait 醒因须含 TERMINATED（obs={:#x}）",
        obs
    );
    assert_eq!(
        svc4(NR_PROCESS_GET_EXIT_CODE as u64, hp as u64, core::ptr::addr_of_mut!(code) as u64, 0),
        0,
        "entrychk: {tag} process_get_exit_code"
    );
    code
}

/// entrychk 探针（prio 8，私有表 A45）：ktest 盖不到的三把刀的 EL0 真路径
/// 断言——ktest 在 `berry_sched::init` 之前跑（`process_start` 成功路径会
/// spawn），入口寄存器也只有在 EL0 入口才观测得到。svc 链全真（非直调
/// handler——[`svc4`]/[`svc6`] 封装，lb_master 同款），断言失败即 panic
/// （`KERNEL PANIC` 带 `at kernel/src/main.rs:<行>`）：
///
/// - **样本一（K1 崩溃退出码）**：process_create + thread_create +
///   process_start(entry = 未映射 VA, bootstrap=0) → 首条取指 I-abort →
///   `user_fault_exit` → wait TERMINATED → `process_get_exit_code` 须等于
///   [`berry_sched::FAULT_EXIT_CODE`]。
/// - **样本二（K2 入口寄存器）**：[`user::user_regchk_code`] 灌两页 VMO、
///   `vmar_map` 到 [0x1000, 0x3000)，VMO 句柄的 TRANSFER 别名作 bootstrap、
///   带 TLS 四元组 process_start → wait TERMINATED → 退出码 0 + `vmo_read`
///   读回暂存区：x6..x18 与 x30 全零、x2..x5 == TLS 四元组、x0 非 0（模板
///   以 x0 句柄写成一次 vmo_write，写成功本身即证 x0 原样）。
/// - **样本三（K5 读准入，样本二同进程内）**：模板第二笔以 vDSO 数据页
///   （EL0 只读页，`AP = 11`）为源缓冲再调一次 `vmo_write`——旧读律下
///   内核代 EL0 读该页被拒，新读律放行；`vmo_read` 读回须等于 vDSO 页头。
///
/// 三样本毕打 `ENTRYCHK ok n=3` 后 [`berry_sched::exit_current`]。句柄有意
/// 不关（lb_master 同款：pinned==0 退出直通不 drain 私有表；映射中 VMO 的
/// 销毁性 close 本就 -EBUSY）。arg 无用——本任务不直取表，句柄全经 svc
/// 链落表（caller_table 经 current_tag 解析）。
extern "C" fn task_entrychk(_arg: usize) -> ! {
    use crate::abi_gen::{
        NR_HANDLE_DUPLICATE, NR_PROCESS_CREATE, NR_PROCESS_START, NR_THREAD_CREATE, NR_VMAR_MAP,
        NR_VMO_COMMIT, NR_VMO_CREATE, NR_VMO_READ, NR_VMO_WRITE, RIGHT_READ, RIGHT_WRITE,
        RIGHTS_SAME,
    };
    // 出参槽（本任务内核栈——svc el1 分支直拷，lb_master 同款）。
    let (mut hp, mut hv, mut hth) = (0u32, 0u32, 0u32);
    // ---- 样本一（K1 崩溃退出码）：首条取指即死的进程，退出码须为负故障码 ----
    assert_eq!(
        svc6(
            NR_PROCESS_CREATE as u64, 0, 0,
            core::ptr::addr_of_mut!(hp) as u64, core::ptr::addr_of_mut!(hv) as u64, 0, 0,
        ),
        0,
        "entrychk: K1 process_create"
    );
    assert_eq!(
        svc4(NR_THREAD_CREATE as u64, hp as u64, 0, core::ptr::addr_of_mut!(hth) as u64),
        0,
        "entrychk: K1 thread_create"
    );
    // sp 仅过非 0/16 对齐门（首条取指即死，栈永不触及）。
    assert_eq!(
        svc6(NR_PROCESS_START as u64, hp as u64, hth as u64, ENTRYCHK_FAULT_ENTRY, 0x4000, 0, 0),
        0,
        "entrychk: K1 process_start（entry = 未映射 VA，bootstrap = 0）"
    );
    let exit1 = entrychk_reap(hp, "K1");
    assert_eq!(
        exit1 as i32,
        berry_sched::FAULT_EXIT_CODE,
        "entrychk: K1 崩溃退出码须为 FAULT_EXIT_CODE，实得 {}",
        exit1 as i32
    );
    // ---- 样本二（K2 入口寄存器）：入口原值经 VMO 回传，内核读回断言 ----
    let (mut hp2, mut hv2, mut hth2, mut hvmo, mut hboot) = (0u32, 0u32, 0u32, 0u32, 0u32);
    let tmpl = crate::user::user_regchk_code();
    assert!(
        tmpl.len() <= ENTRYCHK_VDSO_OFF,
        "entrychk: K5 模板长度 {} 越过回传位 {:#x}",
        tmpl.len(),
        ENTRYCHK_VDSO_OFF
    );
    assert_eq!(
        svc6(
            NR_PROCESS_CREATE as u64, 0, 0,
            core::ptr::addr_of_mut!(hp2) as u64, core::ptr::addr_of_mut!(hv2) as u64, 0, 0,
        ),
        0,
        "entrychk: K2 process_create"
    );
    assert_eq!(
        svc4(NR_VMO_CREATE as u64, 0x2000, 0, core::ptr::addr_of_mut!(hvmo) as u64),
        0,
        "entrychk: K2 vmo_create（2 页：页 0 代码、页 1 栈兼暂存）"
    );
    assert_eq!(svc4(NR_VMO_COMMIT as u64, hvmo as u64, 0, 0x2000), 0, "entrychk: K2 vmo_commit");
    assert_eq!(
        svc6(
            NR_VMO_WRITE as u64, hvmo as u64, tmpl.as_ptr() as u64, 0,
            tmpl.len() as u64, 0, 0,
        ),
        0,
        "entrychk: K2 vmo_write（灌模板）"
    );
    let mut vaddr: u64 = ENTRYCHK_REG_ENTRY;
    assert_eq!(
        svc6(
            NR_VMAR_MAP as u64, hv2 as u64, hvmo as u64, 0,
            core::ptr::addr_of_mut!(vaddr) as u64, 0x2000,
            (RIGHT_READ | RIGHT_WRITE) as u64,
        ),
        0,
        "entrychk: K2 vmar_map"
    );
    assert_eq!(vaddr, ENTRYCHK_REG_ENTRY, "entrychk: K2 vmar_map 实际 VA 偏离请求（{:#x}）", vaddr);
    assert_eq!(
        svc4(NR_THREAD_CREATE as u64, hp2 as u64, 0, core::ptr::addr_of_mut!(hth2) as u64),
        0,
        "entrychk: K2 thread_create"
    );
    // bootstrap = VMO 句柄的 TRANSFER 别名（K4 门正例：迁移前验 RIGHT_TRANSFER；
    // 原件自留——bootstrap 迁走后读回暂存区靠它）。
    assert_eq!(
        svc4(NR_HANDLE_DUPLICATE as u64, hvmo as u64, RIGHTS_SAME, core::ptr::addr_of_mut!(hboot) as u64),
        0,
        "entrychk: K2 handle_duplicate（bootstrap 别名）"
    );
    assert_ne!(hboot, 0, "entrychk: K2 bootstrap 别名须回填");
    // TLS 四元组：四值互异且非零（x2..x5 互换/漏传即假绿不得过）。
    let tls: [u64; 4] = [0x2000, 0x18, 0x20, 0x8];
    assert_eq!(
        svc6(
            NR_PROCESS_START as u64, hp2 as u64, hth2 as u64, ENTRYCHK_REG_ENTRY, ENTRYCHK_REG_SP,
            hboot as u64, tls.as_ptr() as u64,
        ),
        0,
        "entrychk: K2 process_start（bootstrap = VMO 别名，tls_desc 在位）"
    );
    let exit2 = entrychk_reap(hp2, "K2");
    assert_eq!(
        exit2,
        0,
        "entrychk: K2 退出码须 0（非 0 = 模板内 vmo_write 失败，值为负 errno），实得 {}",
        exit2 as i32
    );
    let mut regs = [0u64; ENTRYCHK_REG_SAVED_LEN / 8];
    assert_eq!(
        svc6(
            NR_VMO_READ as u64, hvmo as u64, regs.as_mut_ptr() as u64,
            ENTRYCHK_REG_SAVED_OFF as u64, ENTRYCHK_REG_SAVED_LEN as u64, 0, 0,
        ),
        0,
        "entrychk: K2 vmo_read（暂存区）"
    );
    assert_ne!(regs[0], 0, "entrychk: K2 入口 x0（bootstrap 句柄）须非 0");
    for i in 6..19 {
        assert!(
            regs[i] == 0,
            "entrychk: K2 入口 x{i} 须 0（trampoline eret 前清零），实得 {:#x}",
            regs[i]
        );
    }
    assert!(regs[19] == 0, "entrychk: K2 入口 x30 须 0，实得 {:#x}", regs[19]);
    assert!(
        regs[2..6] == tls,
        "entrychk: K2 入口 x2..x5 须等于 TLS 四元组 {:x?}，实得 {:x?}",
        tls,
        &regs[2..6]
    );
    // ---- 样本三（K5 读准入，样本二同进程内）：模板第二笔以 vDSO 数据页
    //（EL0 只读页，AP=11）为源缓冲经 vmo_write 回传页头——旧读律下内核代
    // EL0 读该页被拒（退出码即 -14），新读律放行。读回须等于 vDSO 页头。----
    let mut head = [0u64; ENTRYCHK_VDSO_LEN / 8];
    assert_eq!(
        svc6(
            NR_VMO_READ as u64, hvmo as u64, head.as_mut_ptr() as u64,
            ENTRYCHK_VDSO_OFF as u64, ENTRYCHK_VDSO_LEN as u64, 0, 0,
        ),
        0,
        "entrychk: K5 vmo_read（vDSO 页头回传）"
    );
    assert_eq!(
        head[0],
        berry_vdsoface::VDSO_MAGIC,
        "entrychk: K5 回传首字须为 vDSO magic，实得 {:#x}",
        head[0]
    );
    assert_eq!(
        head[1],
        berry_hal_aarch64::timer::cntfrq(),
        "entrychk: K5 回传次字须为 CNTFRQ，实得 {}",
        head[1]
    );
    // EL0 LDAR 的独立结果（继 16B 头之后）；不能由 K5 的内核代读顶替。
    let mut motion = 0u64;
    assert_eq!(svc6(NR_VMO_READ as u64, hvmo as u64, core::ptr::addr_of_mut!(motion) as u64,
                    (ENTRYCHK_VDSO_OFF + ENTRYCHK_VDSO_LEN) as u64, 8, 0, 0), 0);
    assert_ne!(motion, 0, "entrychk: 系统动效上限未发布");
    assert_eq!(motion, u64::from(berry_sched::tier::motion_word()));
    // 三样本全过：标记行（n = 样本数，与自证行 `entrychk gate on` 对读）。
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"ENTRYCHK ok n=3\n");
    });
    berry_sched::exit_current()
}

/// S-4 4-3 相 4（smoke-smp `asidroll` 门）：ASID 回卷 quiesce 验收。
/// 四步：①[`aspace::asid_force_near_roll`] 快进；②[`aspace::alloc_asid`]
/// 真回卷（锁内代数 bump + 锁外武装——本核全量失效 + 广播置闩，不等待）；
/// ③显式 [`tlbshoot::roll_quiesce_check`] 驱动（内核任务无 dispatch 尾
/// 等待点——IRQ 开零锁语境内联等待，§3.2 同守）；④断言 + `ASIDR ok n=`
/// 打标。n = 全核回执增量（双核 Others 自核排除——总增量 ≥1 ⟺ 对核已为
/// 本轮回卷做过全量失效；按核取数有抢占-迁移错位面，总数面免疫）。
/// one-shot：打标毕 [`exit_current`]（lb_master 同款）。
extern "C" fn task_asid_roll(_arg: usize) -> ! {
    let ack0 = berry_hal_aarch64::tlbshoot::ack_count(0)
        + berry_hal_aarch64::tlbshoot::ack_count(1);
    crate::aspace::asid_force_near_roll();
    let _last = crate::aspace::alloc_asid(); // 快进后必真回卷（g ≥ 1 断言兜底）
    let g = berry_hal_aarch64::tlbshoot::roll_gen();
    assert!(g >= 1, "asidroll: 回卷代数零前进（force_near_roll 未生效？）");
    berry_hal_aarch64::tlbshoot::roll_quiesce_check();
    let ack1 = berry_hal_aarch64::tlbshoot::ack_count(0)
        + berry_hal_aarch64::tlbshoot::ack_count(1);
    let n = ack1 - ack0;
    assert!(n >= 1, "asidroll: 全核回执零前进（quiesce 回执链断——查 SGI #2 面）");
    let q = berry_hal_aarch64::tlbshoot::quiesced_gen();
    assert!(q >= g, "asidroll: QUIESCED({q}) < ROLL({g})（驱动退出但未追平）");
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"ASIDR ok n=");
        berry_hal_aarch64::uart_put_dec(n as u64);
        // F0-3 观测字段（阴性对照：本相单任务在 CPU0 循环广播、CPU1 走 IRQ
        // 收端路——`self=` 应为 0,0；非零即有预期外的对飞源混入）。
        tlbshoot_obs_fields();
        berry_hal_aarch64::uart_puts(b"\n");
    });
    berry_sched::exit_current()
}

/// tlbs 栅障/收割共用的有界轮询（par_probe 形）：哑 Event `block_current`
/// 超时醒（50ms 步）——master prio 8 醒即抢占采样、睡即让出 CPU0（root/
/// 常驻才有时间片跑 warm/风暴；裸自旋会饿死同核 root）。返回末次观测的
/// `canary_hits(0, slot) + canary_hits(1, slot)`（预算尽仍未达 = 调用方
/// assert 兜底 fail-loud）。deadline = CNTVCT 周期域（block_current 契约
/// ——勿喂 ns，§A118 面）。
fn tlbs_poll(arg: usize, want: usize, slot: usize, budget_vct: u64) -> usize {
    use berry_sched::WakeReason;
    let step = berry_hal_aarch64::timer::cntfrq() / 20; // 50ms 步
    let t0 = berry_hal_aarch64::timer::cntvct();
    loop {
        berry_hal_aarch64::kern_lock::klock_enter();
        // SAFETY: 调用方契约 = IRQ 屏蔽窗（par_probe 同款）。
        let deadline = berry_hal_aarch64::timer::cntvct() + step;
        let r = berry_sched::block_current(arg, TLBS_EV_BIT, deadline);
        assert!(r == WakeReason::Timeout,
                "tlbs: 醒因非 Timeout（哑 Event 永不置位——跨表 wake 面破损）");
        let total = berry_hal_aarch64::trap::canary_hits(0, slot)
            + berry_hal_aarch64::trap::canary_hits(1, slot);
        let expired = berry_hal_aarch64::timer::cntvct().wrapping_sub(t0) > budget_vct;
        let done = total >= want;
        berry_hal_aarch64::kern_lock::klock_exit();
        if done || expired {
            return total;
        }
    }
}

/// tlbs 单轮 canary 舰队装配（S-4 4-4 双轮共用；svc 落脚 = 本任务私有表，
/// caller_table 经 current_tag 取）：进程 + 代码页 + **双 1 页 data VMO**
/// （page0 = canary 写点 @`TLBS_DATA_VA` / page1 = flag 时钟页 @+0x1000
/// ——分体而非合体：合体下 page1 映射钉住 VMO，round B 的 handle_close
/// 永不达 Drop）+ root + `TLBS_WRITER_N` 写者。返回 (Vmar, page0 VMO,
/// page1 VMO)——还帧机制由调用方选（round A decommit / round B close→
/// Drop）。tag 仅入 assert 标签（排障按轮定位）。
fn tlbs_spawn_fleet(tag: &str) -> (u32, u32, u32) {
    use crate::abi_gen::{
        NR_PROCESS_CREATE, NR_PROCESS_START, NR_THREAD_CREATE, NR_THREAD_START,
        NR_VMAR_MAP, NR_VMO_COMMIT, NR_VMO_CREATE, NR_VMO_WRITE, RIGHT_READ, RIGHT_WRITE,
    };
    use crate::user::{user_tlbc_code, TLBS_DATA_VA, TLBS_PAGE1_OFF, USER_CODE_VA};
    let code = user_tlbc_code();
    let (mut hp, mut hv, mut hc) = (0u32, 0u32, 0u32);
    let (mut hd0, mut hd1, mut hth_root) = (0u32, 0u32, 0u32);
    let mut hths = [0u32; TLBS_WRITER_N];
    let mut vaddr: u64;
    // 进程 + 代码页（lb_master 同链 0x31/0x11/0x12/0x15/0x16——svc4/svc6
    // 安全封装，槽为私有栈变量，el1 直拷先例）。
    assert_eq!(
        svc6(
            NR_PROCESS_CREATE as u64, 0, 0,
            core::ptr::addr_of_mut!(hp) as u64,
            core::ptr::addr_of_mut!(hv) as u64, 0, 0,
        ),
        0,
        "tlbs{}: process_create",
        tag
    );
    assert_eq!(
        svc4(
            NR_VMO_CREATE as u64, 0x1000, 0,
            core::ptr::addr_of_mut!(hc) as u64,
        ),
        0,
        "tlbs{}: vmo_create[code]",
        tag
    );
    assert_eq!(svc4(NR_VMO_COMMIT as u64, hc as u64, 0, 0x1000), 0,
               "tlbs{}: vmo_commit[code]", tag);
    assert_eq!(
        svc6(
            NR_VMO_WRITE as u64, hc as u64, code.as_ptr() as u64, 0,
            code.len() as u64, 0, 0,
        ),
        0,
        "tlbs{}: vmo_write[code]",
        tag
    );
    vaddr = USER_CODE_VA as u64;
    assert_eq!(
        svc6(
            NR_VMAR_MAP as u64, hv as u64, hc as u64, 0,
            core::ptr::addr_of_mut!(vaddr) as u64, 0x1000,
            (RIGHT_READ | RIGHT_WRITE) as u64,
        ),
        0,
        "tlbs{}: vmar_map[code]",
        tag
    );
    assert_eq!(vaddr as usize, USER_CODE_VA, "tlbs{}: code VA 偏离请求", tag);
    // 双 1 页 data VMO。page1（flag 页）：+0x0 clock 出参 / +0x10 flag；
    // commit 清零 = flag 天然 0，参与者风暴轮询至 master 放行。
    assert_eq!(
        svc4(
            NR_VMO_CREATE as u64, 0x1000, 0,
            core::ptr::addr_of_mut!(hd0) as u64,
        ),
        0,
        "tlbs{}: vmo_create[page0]",
        tag
    );
    assert_eq!(svc4(NR_VMO_COMMIT as u64, hd0 as u64, 0, 0x1000), 0,
               "tlbs{}: vmo_commit[page0]", tag);
    vaddr = TLBS_DATA_VA as u64;
    assert_eq!(
        svc6(
            NR_VMAR_MAP as u64, hv as u64, hd0 as u64, 0,
            core::ptr::addr_of_mut!(vaddr) as u64, 0x1000,
            (RIGHT_READ | RIGHT_WRITE) as u64,
        ),
        0,
        "tlbs{}: vmar_map[page0]",
        tag
    );
    assert_eq!(vaddr as usize, TLBS_DATA_VA, "tlbs{}: page0 VA 偏离请求", tag);
    assert_eq!(
        svc4(
            NR_VMO_CREATE as u64, 0x1000, 0,
            core::ptr::addr_of_mut!(hd1) as u64,
        ),
        0,
        "tlbs{}: vmo_create[page1]",
        tag
    );
    assert_eq!(svc4(NR_VMO_COMMIT as u64, hd1 as u64, 0, 0x1000), 0,
               "tlbs{}: vmo_commit[page1]", tag);
    vaddr = (TLBS_DATA_VA + TLBS_PAGE1_OFF) as u64;
    assert_eq!(
        svc6(
            NR_VMAR_MAP as u64, hv as u64, hd1 as u64, 0,
            core::ptr::addr_of_mut!(vaddr) as u64, 0x1000,
            (RIGHT_READ | RIGHT_WRITE) as u64,
        ),
        0,
        "tlbs{}: vmar_map[page1]",
        tag
    );
    assert_eq!(vaddr as usize, TLBS_DATA_VA + TLBS_PAGE1_OFF,
               "tlbs{}: page1 VA 偏离请求", tag);
    // root（spread=false 恒家核）+ 写者（thread_start spread=true）。写者的
    // 目标核由调用方置位的舰队放置目标钉在对核（`fleet_spawn`）——canary 量的
    // 是跨核失效，写者落在对核是前置条件；放置启发式读两环长度，留下的任务堆
    // 到对核、本核环又短的时候整批写者会全落本核（雷册 §A177）。sp = page1 顶
    // 内错落（asm 不压栈——纯合法垫；page1 恒映射，永不随 page0 unmap 撤）。
    assert_eq!(
        svc4(
            NR_THREAD_CREATE as u64, hp as u64, 0,
            core::ptr::addr_of_mut!(hth_root) as u64,
        ),
        0,
        "tlbs{}: thread_create[root]",
        tag
    );
    let sp_root = (TLBS_DATA_VA + 0x1FF0) as u64; // page1 顶（16 对齐）
    assert_eq!(
        svc6(
            NR_PROCESS_START as u64, hp as u64, hth_root as u64,
            USER_CODE_VA as u64, sp_root, 0, 0,
        ),
        0,
        "tlbs{}: process_start[root]",
        tag
    );
    TLBS_ROOT_H.store(hth_root, core::sync::atomic::Ordering::Relaxed);
    for i in 0..TLBS_WRITER_N {
        assert_eq!(
            svc4(
                NR_THREAD_CREATE as u64, hp as u64, 0,
                core::ptr::addr_of_mut!(hths[i]) as u64,
            ),
            0,
            "tlbs{}: thread_create[{}]",
            tag,
            i
        );
        let sp = (TLBS_DATA_VA + 0x1F00 - i * 0x40) as u64; // 0x1F00..0x1E40
        assert_eq!(
            svc6(
                NR_THREAD_START as u64, hths[i] as u64,
                USER_CODE_VA as u64, sp, 0, 0, 0,
            ),
            0,
            "tlbs{}: thread_start[{}]",
            tag,
            i
        );
    }
    (hv, hd0, hd1)
}

/// tlbs 还帧机制（S-4 4-4 冻结规格「decommit 与 Drop 双构造」）。
enum TlbsFree {
    /// round A：`vmo_decommit`——VMO 对象活、页帧还 buddy。
    Decommit,
    /// round B：`handle_close`——引用归零走 VMO Drop 还帧（与生产进程
    /// teardown 同机制「join 同形」）。
    Drop,
}

/// tlbs 单轮 canary 五步（增量口径——槽 hits 跨轮累计不打清零，断言全用
/// Δ）：①舰队 spawn；②warm 栅障（Δslot1 == P + Δwarm[1]≥1——写者落对核由
/// 舰队放置目标构造，这条断言量的是采纳后的结果）；③unmap page0（整方法 PT 锁 + 本核 tlbi_aside1(进程 ASID)
/// + SGI #2 广播即发，SVC dispatch 尾零锁等回执——svc 返回即全核失效毕）
/// + 还帧（按 `how`）+ 复用（新 vmo_create+commit 吸收还帧，**不回 map
/// 同 VA**——回 map 则 canary 写命中新映射不 fault）；④放行 flag（page1
/// VMO off 0x10，内核侧写帧——EL0 同帧可见）；⑤收割（Δslot0 恰 == P +
/// Δhits[1][0]≥1 = 对核 stale 已被广播打掉；计数不足 = 有写入成功 =
/// stale 残留 = shootdown 断链面）。reuse 句柄泄漏持有（表随任务常驻——
/// lb_master 同合同）。
fn tlbs_round(arg: usize, tag: &str, how: TlbsFree, budget: u64) {
    use crate::abi_gen::{
        NR_HANDLE_CLOSE, NR_VMAR_UNMAP, NR_VMO_COMMIT, NR_VMO_CREATE, NR_VMO_DECOMMIT,
        NR_VMO_WRITE,
    };
    use crate::user::TLBS_DATA_VA;
    let hits = |slot: usize| {
        berry_hal_aarch64::trap::canary_hits(0, slot)
            + berry_hal_aarch64::trap::canary_hits(1, slot)
    };
    // ① 先取 warm 基线再 spawn 舰队（对抗审查 R0）：spawn 尾 thread_start
    // 经 place→enqueue_with_kick 在 **syscall 内**即发 SGI_RESCHEDULE——CPU1
    // 写者即刻可跑且其 probe 命中路径零锁（EL0 canary 早退臂），可先于本核
    // 落地；基线取在 spawn 后 = 早到 probe 被吸进基线 → Δslot1 恒差 1 →
    // warm 栅栏烧满 budget 假红（CI 争用/宿主抢占可翻面）。spawn 前取 = 本
    // 轮参与者尚不存在（round B 时上轮舰队已全退出——Δslot0==P 收割门保证
    // 命中先于 thread_exit）、槽跨轮常驻累计，Δ 口径不变。
    let w_base = hits(1);
    let w1_base = berry_hal_aarch64::trap::canary_hits(1, 1);
    // 舰队起法的断言标签沿用本相的 `tlbs{tag}` 前缀。
    let fleet_tag = if tag == "A" { "tlbsA" } else { "tlbsB" };
    let (hv, hd0, hd1) = fleet_spawn(fleet_tag, TLBS_WRITER_N, || tlbs_spawn_fleet(tag));
    // ② warm 栅障：Δslot1 == P（每参与者必经 warm str×4 → probe fault 才
    // 入风暴环，Δ到位 ⟺ 本轮 P 份旧映射 TLB 驻留毕）。
    tlbs_poll(arg, w_base + TLBS_PARTICIPANTS, 1, budget);
    let wd = hits(1) - w_base;
    assert!(
        wd >= TLBS_PARTICIPANTS,
        "tlbs{}: warm 栅障超时（Δslot1 {}/{}——参与者未起或 slot1 未接）",
        tag,
        wd,
        TLBS_PARTICIPANTS
    );
    assert!(
        berry_hal_aarch64::trap::canary_hits(1, 1) > w1_base,
        "tlbs{}: 本轮写者全落 CPU0（Δwarm[1]=0）——舰队放置目标是对核，查放置目标与偷回面",
        tag
    );
    {
        let (wc0, wc1) = (
            berry_hal_aarch64::trap::canary_hits(0, 1),
            berry_hal_aarch64::trap::canary_hits(1, 1),
        );
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"tlbs");
            berry_hal_aarch64::uart_puts(tag.as_bytes());
            berry_hal_aarch64::uart_puts(b" warm c0=");
            berry_hal_aarch64::uart_put_dec(wc0 as u64);
            berry_hal_aarch64::uart_puts(b" c1=");
            berry_hal_aarch64::uart_put_dec(wc1 as u64);
            berry_hal_aarch64::uart_puts(b"\n");
        });
    }
    // ③ unmap + 还帧（双构造分岔点）+ 复用。
    let h_base = hits(0);
    let (c0_base, c1_base) = (
        berry_hal_aarch64::trap::canary_hits(0, 0),
        berry_hal_aarch64::trap::canary_hits(1, 0),
    );
    assert_eq!(
        svc4(NR_VMAR_UNMAP as u64, hv as u64, TLBS_DATA_VA as u64, 0x1000),
        0,
        "tlbs{}: vmar_unmap[page0]",
        tag
    );
    match how {
        TlbsFree::Decommit => {
            assert_eq!(svc4(NR_VMO_DECOMMIT as u64, hd0 as u64, 0, 0x1000), 0,
                       "tlbs{}: vmo_decommit[page0]", tag);
            // 维度差分（审查 R3）：Decommit 后 VMO 对象仍活——同 VMO 再
            // commit 须成功（两臂互换/close 形态变异时此断言红）。
            assert_eq!(svc4(NR_VMO_COMMIT as u64, hd0 as u64, 0, 0x1000), 0,
                       "tlbs{}: 维度差分[Decommit: VMO 应活——commit-again]", tag);
        }
        TlbsFree::Drop => {
            // 真实不变量（审查 R2 改述）：此刻舰队 5 线程**仍在风暴环内存活**
            // （flag 步④才置位），close 归零的依据不是「已退出」而是——
            // 参与者不持任何 VMO ObjRef（子进程表出生为空、只调 clock_read/
            // thread_exit，纯 VA 经 TLB 访存不取引用）+ unmap 已 untrack_map
            // 撤 mapcnt → refs==1（仅本任务表槽）过 -EBUSY 拒面 → Drop 还帧。
            assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hd0 as u64, 0, 0), 0,
                       "tlbs{}: handle_close[page0]", tag);
            // 维度差分（审查 R3）：close 后 handle 应已死——写之须非 0
            // （两臂互换/decommit 形态变异时此断言红）。
            assert!(svc6(NR_VMO_WRITE as u64, hd0 as u64, &1u8 as *const u8 as u64, 0, 1, 0, 0) != 0,
                    "tlbs{}: 维度差分[Drop: handle 应死——write 须非 0]", tag);
        }
    }
    // 注：decommit/Drop 的「帧真还 buddy」账回归不在本门观测面（TLB 面归
    // canary 断言链、帧账归 ktest VMO 面——互不代偿，审查 R3 边界记录）。
    let mut hr = 0u32;
    assert_eq!(
        svc4(
            NR_VMO_CREATE as u64, 0x1000, 0,
            core::ptr::addr_of_mut!(hr) as u64,
        ),
        0,
        "tlbs{}: vmo_create[reuse]",
        tag
    );
    assert_eq!(svc4(NR_VMO_COMMIT as u64, hr as u64, 0, 0x1000), 0,
               "tlbs{}: vmo_commit[reuse]", tag);
    // ④ 放行 flag：参与者出风暴环 → 写旧 VA → 期望 fault。
    let one: u8 = 1;
    assert_eq!(
        svc6(
            NR_VMO_WRITE as u64, hd1 as u64,
            core::ptr::addr_of!(one) as u64, 0x10, 1, 0, 0,
        ),
        0,
        "tlbs{}: vmo_write[flag]",
        tag
    );
    // ⑤ 收割：Δslot0 恰 == P（模板写点恰一次 + 静默恢复后 thread_exit
    // 不复触）。
    tlbs_poll(arg, h_base + TLBS_PARTICIPANTS, 0, budget);
    let (c0_now, c1_now) = (
        berry_hal_aarch64::trap::canary_hits(0, 0),
        berry_hal_aarch64::trap::canary_hits(1, 0),
    );
    let hd = (c0_now + c1_now) - h_base;
    if hd < TLBS_PARTICIPANTS {
        use crate::abi_gen::SIGNAL_TERMINATED;
        use crate::syscall::NR_OBJECT_WAIT_ONE;
        let rh = TLBS_ROOT_H.load(core::sync::atomic::Ordering::Relaxed);
        let mut obs = 0u64;
        let rr = svc6(
            NR_OBJECT_WAIT_ONE as u64, rh as u64, SIGNAL_TERMINATED, 0,
            core::ptr::addr_of_mut!(obs) as u64, 0, 0,
        );
        berry_hal_aarch64::kern_lock::with_print_lock(|| {
            berry_hal_aarch64::uart_puts(b"tlbs");
            berry_hal_aarch64::uart_puts(tag.as_bytes());
            berry_hal_aarch64::uart_puts(b" rootpoll ret=");
            berry_hal_aarch64::uart_put_dec(rr as u64);
            berry_hal_aarch64::uart_puts(b" obs=");
            berry_hal_aarch64::uart_put_dec(obs);
            berry_hal_aarch64::uart_puts(b"\n");
        });
    }
    assert!(
        hd >= TLBS_PARTICIPANTS,
        "tlbs{}: canary 收割超时（Δslot0 {}/{}——Δc0={} Δc1={}；计数不足 = 有写入成功 = stale 残留 = shootdown 断链）",
        tag,
        hd,
        TLBS_PARTICIPANTS,
        c0_now - c0_base,
        c1_now - c1_base
    );
    assert!(
        c1_now > c1_base,
        "tlbs{}: 对核 canary 零命中（Δhits[1][0]=0——CPU1 写入成功 = SGI #2 广播失效面）",
        tag
    );
    assert_eq!(hd, TLBS_PARTICIPANTS, "tlbs{}: canary 命中超额（重触面?）", tag);
}

/// S-4 4-4 相 5（smoke-smp `tlbs` 门）：TLB shootdown canary 压测验收。
/// canary 五步 × 双轮（SMP-S4 草案 §2 4-4 冻结规格「decommit 与 Drop 双
/// 构造」；§5.1 变异标定兼任答案）：round A 还帧 = vmo_decommit / round B
/// 还帧 = handle_close→Drop（与生产 teardown 同机制）。每轮 5 参与者
/// （root spread=false 家核 + 4 写者，舰队放置目标钉到对核），warm
/// str 旧 VA 驻留 TLB → probe fault 汇报（slot1）→ SVC 风暴轮询（每迭代
/// 一次 clock_read = 对核满载荷 SVC 中发 shootdown——P0 死锁环钉进可断言
/// 面）→ unmap+广播+还帧+复用（不回 map 同 VA）→ 放行 flag → 写旧 VA
/// 期望 fault（slot0 增量恰 == 参与者数 + Δhits[1][0]≥1）。变异形态（去
/// tlbi/去广播）→ 对核写入成功 → 计数不足 → assert 炸 = canary 在 TCG
/// 上真 红。one-shot：双轮毕打标 `TLBS ok n=`（n = 两轮 slot0 命中总
/// 数 = 2×参与者数——三面钉同值：本注释、`TLBS ok` 行、smoke 相 5 断言）
/// 后 exit_current。
extern "C" fn task_tlbs(arg: usize) -> ! {
    use crate::user::TLBS_DATA_VA;
    // 先等 boot 演示面的 ai_demo 收尾再起舰队（时敏断言不得与满载荷舰队同场）。
    wait_ai_demo_done(arg, TLBS_EV_BIT, b"tlbs");
    // canary 槽双核双槽武装（幂等——双轮同 VA；远程 arm：master CPU0 写、
    // 故障核消费。probe = base + `TLBS_PROBE_OFF`，与模板 movz 单源）。
    for cpu in 0..berry_hal_aarch64::trap::CANARY_CPUS {
        berry_hal_aarch64::trap::canary_arm(cpu, 0, TLBS_DATA_VA); // slot0：写点
        berry_hal_aarch64::trap::canary_arm(cpu, 1, TLBS_DATA_VA + crate::user::TLBS_PROBE_OFF); // slot1：probe
    }
    let budget = 8 * berry_hal_aarch64::timer::cntfrq();
    tlbs_round(arg, "A", TlbsFree::Decommit, budget);
    tlbs_round(arg, "B", TlbsFree::Drop, budget);
    // 双轮总账：恰 2×P（每参与者写点恰一次、跨轮槽累计）。
    let n = berry_hal_aarch64::trap::canary_hits(0, 0)
        + berry_hal_aarch64::trap::canary_hits(1, 0);
    assert_eq!(n, 2 * TLBS_PARTICIPANTS, "tlbs: 双轮总命中 {n} != {}（重触/漏触面?）",
               2 * TLBS_PARTICIPANTS);
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"TLBS ok n=");
        berry_hal_aarch64::uart_put_dec(n as u64);
        // F0-3 观测字段（阴性对照：本相单发送者——master 独占 unmap，写者在
        // CPU1 只做 clock_read 与 canary、不广播——`self=` 应为 0,0）。
        tlbshoot_obs_fields();
        berry_hal_aarch64::uart_puts(b"\n");
    });
    berry_sched::exit_current()
}

/// 门控压测 master 起舰队前先等 boot 演示面的 ai_demo 收尾。ai_demo 的两条断言
///（注入后 bench RT 噪声底、注入探针的 clamp 观测）是时敏断言；舰队写者 prio 0
/// 满载荷自旋，与它同场即把它们搅红——TLBS 数据页迁址后相 5 首次可达时实抓
///（门控双核靴十三靴五次）。等法 = 哑 Event 超时节拍轮询（`ev_bit` 是该 master
/// 的哑用户位，永不置位，唯一醒因 Timeout）；帽 60 秒（与 ALLOC 沉降帽同量级——TCG 下
/// 客机钟就是墙钟，慢宿主上 ai_demo 收尾本身就要几十秒），到帽打一行再照常起舰队
///（`tag` 是 master 名——随后的时敏断言若红，先看有没有这一行）；ai_demo 没被 spawn
/// 的靴（s5c 探针 g1/g2 验证模式）直接放行。
fn wait_ai_demo_done(arg: usize, ev_bit: u64, tag: &[u8]) {
    use berry_sched::WakeReason;
    if !AI_DEMO_ON.load(core::sync::atomic::Ordering::Acquire)
        || AI_DEMO_DONE.load(core::sync::atomic::Ordering::Acquire)
    {
        return;
    }
    let step = berry_hal_aarch64::timer::cntfrq() / 20;
    let cap = 60 * berry_hal_aarch64::timer::cntfrq();
    let t0 = berry_hal_aarch64::timer::cntvct();
    while !AI_DEMO_DONE.load(core::sync::atomic::Ordering::Acquire) {
        if berry_hal_aarch64::timer::cntvct().wrapping_sub(t0) > cap {
            berry_hal_aarch64::kern_lock::with_print_lock(|| {
                berry_hal_aarch64::uart_puts(b"storm: ai_demo not done within 60s, fleet=");
                berry_hal_aarch64::uart_puts(tag);
                berry_hal_aarch64::uart_puts(b" starts anyway\n");
            });
            return;
        }
        berry_hal_aarch64::kern_lock::klock_enter();
        let deadline = berry_hal_aarch64::timer::cntvct() + step;
        let r = berry_sched::block_current(arg, ev_bit, deadline);
        berry_hal_aarch64::kern_lock::klock_exit();
        assert!(r == WakeReason::Timeout, "storm: 等 ai_demo 收尾的醒因非 Timeout");
    }
}

// ---- S-5b 相 6/7：storm fleet（ALLOC churn / HT 风暴双核 EL0 压测）----

/// alloc 哑 Event 的用户位（S-5b 相 6，占用登记见 [`USER_SIGNAL_BITS`]——
/// TLBS_EV_BIT 的续位）。永不置位：唯一醒因 Timeout（storm_poll 节拍——
/// 计数面是 data VMO 窗口轮询，非事件面）。
const ALLOC_EV_BIT: u64 = 1 << 44;
/// ht 哑 Event 的用户位（S-5b 相 7，同上——ALLOC_EV_BIT 的续位）。
const HT_EV_BIT: u64 = 1 << 45;

/// pp 哑 Event 的用户位（S-5c 相 8，同上——HT_EV_BIT 的续位）。
const PP_EV_BIT: u64 = 1 << 46;

/// soakload 哑 Event 的用户位（S-5d，占用登记见 [`USER_SIGNAL_BITS`]——
/// PP_EV_BIT 的续位）。永不置位：唯一醒因 Timeout（master 永睡节拍）。
const SOAKLOAD_EV_BIT: u64 = 1 << 47;
/// lat 握手 Event 的用户位（G3-4 bench-lat IPC 路，占用登记见
/// [`USER_SIGNAL_BITS`]——SOAKLOAD_EV_BIT 的续位）。**会被置位**（waker
/// 经 wake_matching 按位唤醒 sleeper）——与哑 Event 族相反的真握手位；
/// 位本身不锁存（wake_matching 只扫睡眠队不写 Event 态），漏醒由 waker
/// 侧 n==1 断言 + sleeper 侧醒因/醒时断言双 L0 执法兜底。
const LAT_EV_BIT: u64 = 1 << 48;

/// bench-lat SGI 路位签名（G3-4b，占用登记见 [`USER_SIGNAL_BITS`]——
/// LAT_EV_BIT 的续位）。与 IPC 路不同源的两用位：EL0 sleeper `wait_one`
/// 的请求位（位签名 = 内核钩子双过滤之一）+ 内核 waker `Event::signal`
/// 真置位（跨核睡的醒来重验靠它命中——`wake_matching` 只扫睡眠队不写
/// Event 态，位不锁存即重验失败再睡 = 漏醒）。sleeper 逐轮 `object_signal`
/// clear 消费（§A61 清位纪律）——下轮 wait 前 Event 态恒零，恒真睡不 poll。
pub(crate) const LAT_SGI_BIT: u64 = 1 << 49;

/// 置位期间起舰队并数两头的采纳数：返回（`spawn` 的结果，目标核上的采纳数，master 所在核上的
/// 采纳数）。目标 = master 的对核（master 是无表内核任务，恒 CPU0）。读数在置位前、判读在清除后，
/// 两头都读，只数从 master 所在核发起的放置——对核上的采纳不少于该落对核的任务数（place() 读到了
/// 目标），本核上的采纳为零（目标没写成自己所在核；只读目标核一头时这一差错会跟着错过去）。`spawn` 里起
/// root 与写者：root 不可铺核，在
/// place() 的早退里回家核，不计采纳。判读与失败出口归调用方：main.rs 的 master 走 [`fleet_spawn`]，
/// ktest.rs 的臂（PTCHURN）走它自己的响亮失败行。`spawn` 里 panic 时目标留在置位——那一靴本来就红，
/// 各门控相各是独立的一靴。
pub(crate) fn fleet_spawn_counted<R>(spawn: impl FnOnce() -> R) -> (R, usize, usize) {
    // 目标 = master 的对核（master 是无表内核任务，恒 CPU0）。
    let master_cpu = berry_hal_aarch64::smp::cpu_id();
    let fleet_cpu = 1 - master_cpu;
    let fleet_hits0 = berry_sched::fleet_hits(master_cpu, fleet_cpu);
    let master_hits0 = berry_sched::fleet_hits(master_cpu, master_cpu);
    berry_sched::set_fleet_cpu(Some(fleet_cpu));
    let r = spawn();
    berry_sched::set_fleet_cpu(None);
    (
        r,
        berry_sched::fleet_hits(master_cpu, fleet_cpu) - fleet_hits0,
        berry_sched::fleet_hits(master_cpu, master_cpu) - master_hits0,
    )
}

/// 门控舰队的起法（配 [`storm_spawn_fleet`] 与 [`tlbs_spawn_fleet`]）：置位期间
/// 起舰队，写者恒落 master 的对核；以采纳数自证，不过即 panic（两头读的规矩见
/// [`fleet_spawn_counted`]）。调用方 = 以「写者落在对核」为前置条件的门控 master
/// （TLB canary、PP、soakload），同一靴至多一个（放置目标是全局单槽）。
fn fleet_spawn<R>(tag: &str, writer_n: usize, spawn: impl FnOnce() -> R) -> R {
    let (r, fleet_adopted, master_adopted) = fleet_spawn_counted(spawn);
    assert!(
        fleet_adopted >= writer_n,
        "{}: 舰队放置目标被对核采纳 {} 次，少于写者数 {}——写者没过 place() 的前四条律、place() 没读到目标，或窗口被清掉",
        tag,
        fleet_adopted,
        writer_n
    );
    assert!(
        master_adopted == 0,
        "{}: 舰队放置目标被本核采纳 {} 次——目标写成了自己所在核",
        tag,
        master_adopted
    );
    r
}

/// storm 舰队装配（S-5b 相 6/7 + S-5c 相 8 共用；svc 落脚 = 本任务私有表，
/// caller_table 经 current_tag 取）：进程 + 代码页 + 单 data VMO
/// （(2+`writer_n`) 页 = flag 页@0 + root 窗口页@1 + 写者窗口页@2..——与
/// tlbs 分体双 VMO 不同形：flag 与窗口同 VMO 且全程恒映射，churn 对象
/// （VMO/Event）每轮独立 create/close 对消）+ root（process_start
/// spread=false 恒家核，x0=bootstrap=0）+ `writer_n` 写者（thread_start
/// spread=true，x0=`writer_arg`——相 8 PP 双角色模板 arg 分流用）。写者的
/// 落核：PP 与 soakload 的 master 经 `fleet_spawn` 调用，置位期间写者恒落
/// 对核；ALLOC/HT 与 latsgi 的调用交给放置启发式（K=2 读两环长度，常态是
/// 对核）——ALLOC/HT 的断言是两核的合计，latsgi 的睡眠者自己逐轮断言落核。
/// sp = 各自窗口页顶内错落（模板 SP 自推导窗口基——错落纯防未来模板压栈，
/// 同页同基）。返回 (process, Vmar, data VMO)——两 handle 随
/// master 表常驻（reuse 句柄泄漏持有，lb_master 同合同）。tag 仅入
/// assert 标签。
fn storm_spawn_fleet(tag: &str, code: &'static [u8], writer_n: usize, writer_arg: u64)
    -> (u32, u32, u32)
{
    use crate::abi_gen::{
        NR_PROCESS_CREATE, NR_PROCESS_START, NR_THREAD_CREATE, NR_THREAD_START,
        NR_VMAR_MAP, NR_VMO_COMMIT, NR_VMO_CREATE, NR_VMO_WRITE, RIGHT_READ, RIGHT_WRITE,
    };
    use crate::user::{STORM_DATA_VA, USER_CODE_VA};
    debug_assert!(writer_n > 0 && writer_n <= STORM_WRITER_N, "storm: writer_n 域");
    let (mut hp, mut hv, mut hc) = (0u32, 0u32, 0u32);
    let (mut hd, mut hth_root) = (0u32, 0u32);
    let mut hths = [0u32; STORM_WRITER_N];
    let mut vaddr: u64;
    // 进程 + 代码页（tlbs_spawn_fleet 同链 0x31/0x11/0x12/0x15/0x16——svc4/
    // svc6 安全封装，槽为私有栈变量，el1 直拷先例）。
    assert_eq!(
        svc6(
            NR_PROCESS_CREATE as u64, 0, 0,
            core::ptr::addr_of_mut!(hp) as u64,
            core::ptr::addr_of_mut!(hv) as u64, 0, 0,
        ),
        0,
        "storm{}: process_create",
        tag
    );
    assert_eq!(
        svc4(
            NR_VMO_CREATE as u64, 0x1000, 0,
            core::ptr::addr_of_mut!(hc) as u64,
        ),
        0,
        "storm{}: vmo_create[code]",
        tag
    );
    assert_eq!(svc4(NR_VMO_COMMIT as u64, hc as u64, 0, 0x1000), 0,
               "storm{}: vmo_commit[code]", tag);
    assert_eq!(
        svc6(
            NR_VMO_WRITE as u64, hc as u64, code.as_ptr() as u64, 0,
            code.len() as u64, 0, 0,
        ),
        0,
        "storm{}: vmo_write[code]",
        tag
    );
    vaddr = USER_CODE_VA as u64;
    assert_eq!(
        svc6(
            NR_VMAR_MAP as u64, hv as u64, hc as u64, 0,
            core::ptr::addr_of_mut!(vaddr) as u64, 0x1000,
            (RIGHT_READ | RIGHT_WRITE) as u64,
        ),
        0,
        "storm{}: vmar_map[code]",
        tag
    );
    assert_eq!(vaddr as usize, USER_CODE_VA, "storm{}: code VA 偏离请求", tag);
    // data VMO 一炉（(2+writer_n) 页）：页 0 = go-flag（commit 清零天然
    // 0——参与者自旋至 master 放行；相 8 PP 无 go-flag，页 0 空置保布局）
    // ；页 1 = root 窗口、页 2..=1+writer_n = 写者窗口（SP 自推导）。
    let data_len = ((2 + writer_n) * 0x1000) as u64;
    assert_eq!(
        svc4(
            NR_VMO_CREATE as u64, data_len, 0,
            core::ptr::addr_of_mut!(hd) as u64,
        ),
        0,
        "storm{}: vmo_create[data]",
        tag
    );
    assert_eq!(svc4(NR_VMO_COMMIT as u64, hd as u64, 0, data_len), 0,
               "storm{}: vmo_commit[data]", tag);
    vaddr = STORM_DATA_VA as u64;
    assert_eq!(
        svc6(
            NR_VMAR_MAP as u64, hv as u64, hd as u64, 0,
            core::ptr::addr_of_mut!(vaddr) as u64, data_len,
            (RIGHT_READ | RIGHT_WRITE) as u64,
        ),
        0,
        "storm{}: vmar_map[data]",
        tag
    );
    assert_eq!(vaddr as usize, STORM_DATA_VA, "storm{}: data VA 偏离请求", tag);
    // root（spread=false 恒家核）+ 写者（thread_start spread=true；落核见
    // 头注）。ALLOC/HT/latsgi 的调用不钉舰队放置目标——ALLOC/HT 的断言是
    // 合计式，不要求写者在对核；latsgi 的睡眠者逐轮断言自己在 CPU1。
    // sp = 各自窗口页顶内错落（页 1..=P，
    // 0xFF0 顶/写者逐个 -0x40——16 对齐门 + 页内不越界）。
    assert_eq!(
        svc4(
            NR_THREAD_CREATE as u64, hp as u64, 0,
            core::ptr::addr_of_mut!(hth_root) as u64,
        ),
        0,
        "storm{}: thread_create[root]",
        tag
    );
    let sp_root = (STORM_DATA_VA + 0x1FF0) as u64; // 页 1 顶（16 对齐）
    assert_eq!(
        svc6(
            NR_PROCESS_START as u64, hp as u64, hth_root as u64,
            USER_CODE_VA as u64, sp_root, 0, 0,
        ),
        0,
        "storm{}: process_start[root]",
        tag
    );
    for i in 0..writer_n {
        assert_eq!(
            svc4(
                NR_THREAD_CREATE as u64, hp as u64, 0,
                core::ptr::addr_of_mut!(hths[i]) as u64,
            ),
            0,
            "storm{}: thread_create[{}]",
            tag,
            i
        );
        let sp = (STORM_DATA_VA + (2 + i) * 0x1000 + 0xFF0 - i * 0x40) as u64;
        assert_eq!(
            svc6(
                NR_THREAD_START as u64, hths[i] as u64,
                USER_CODE_VA as u64, sp, writer_arg, 0, 0,
            ),
            0,
            "storm{}: thread_start[{}]",
            tag,
            i
        );
    }
    (hp, hv, hd)
}

/// storm 窗口 8B 读（master 轮询面）：svc vmo_read 直读 data VMO 窗口
/// 字段（el1 直拷先例——buf 内核栈裸指针）。`idx` = 参与者序（0=root）。
fn storm_win_read(hd: u32, idx: usize, off: usize) -> u64 {
    use crate::abi_gen::NR_VMO_READ;
    let mut v = 0u64;
    let off = ((1 + idx) * 0x1000 + off) as u64;
    assert_eq!(
        svc6(
            NR_VMO_READ as u64, hd as u64,
            core::ptr::addr_of_mut!(v) as u64, off, 8, 0, 0,
        ),
        0,
        "storm: vmo_read[win{}+{off:#x}]",
        idx
    );
    v
}

/// storm master 有界轮询（tlbs_poll 同形）：哑 Event `block_current` 超时
/// 醒（50ms 步——master prio 8 醒即抢占采样、睡即让出 CPU0，裸自旋会饿死
/// 同核 root）；每醒扫全窗（err>0 即红早断 / 全 done 即收）。`parts`/
/// `rounds` = 参与者数与各自轮数（相 6/7 = STORM 常量；相 8 PP = 2×
/// PP_ROUNDS）——DONE 面满值 = rounds×parts、READY 面满值 = parts。返回
/// (err 和, done 和)——预算尽仍未达 = 调用方 assert 兜底 fail-loud。
/// deadline = CNTVCT 周期域（§A118）。**窗读在 klock 窗外**（与 tlbs_poll
/// 的关键差异：观测面是 svc vmo_read 而非原子计数——svc dispatch 自带
/// 锁窗，外层再包 klock = 重入死锁，S-5b 首跑实证；block_current 仍须
/// 锁窗内调用——tlbs_poll 同契约）。
fn storm_poll(arg: usize, ev_bit: u64, hd: u32, budget_vct: u64, done_off: usize,
              parts: usize, rounds: usize) -> (u64, u64)
{
    use berry_sched::WakeReason;
    let step = berry_hal_aarch64::timer::cntfrq() / 20; // 50ms 步
    let t0 = berry_hal_aarch64::timer::cntvct();
    loop {
        berry_hal_aarch64::kern_lock::klock_enter();
        // SAFETY: 调用方契约 = IRQ 屏蔽窗（tlbs_poll 同款）。
        let deadline = berry_hal_aarch64::timer::cntvct() + step;
        let r = berry_sched::block_current(arg, ev_bit, deadline);
        berry_hal_aarch64::kern_lock::klock_exit();
        assert!(r == WakeReason::Timeout,
                "storm: 醒因非 Timeout（哑 Event 永不置位——跨表 wake 面破损）");
        // 锁窗外扫窗（svc 面自带锁窗——见头注）。done_off = 收割槽偏移，
        // 满值随形态：DONE（完成轮数）= rounds×parts；READY（就绪位）= parts。
        let (mut errs, mut dones) = (0u64, 0u64);
        for i in 0..parts {
            errs += storm_win_read(hd, i, STORM_WIN_ERR);
            dones += storm_win_read(hd, i, done_off);
        }
        let full = if done_off == STORM_WIN_DONE {
            (rounds * parts) as u64
        } else {
            parts as u64
        };
        let expired = berry_hal_aarch64::timer::cntvct().wrapping_sub(t0) > budget_vct;
        let done = dones >= full || errs > 0;
        if done || expired {
            return (errs, dones);
        }
    }
}

/// S-5b 相 6（smoke-smp `alloc` 门）：双核 EL0 分配器 churn 压测验收。
/// 载荷 = root + 4 写者 × 64 轮 vmo create/commit/write/close（模板
/// `__user_allocst`——瞬态 VMO 每轮对消）。验收链：①舰队 spawn（线程
/// park 在 go-flag 自旋——纯 EL0 装载环零内核态面）；②**水位基线快照**
/// （go-flag 使基线语义完美：fleet 帧 + data VMO 全已在册，唯瞬态 churn
/// VMO 来去）+ per-CPU sw 基线；③放行 flag（svc vmo_write 写 data VMO
/// off 0——EL0 同帧可见）；④有界轮询至全 done/err/超时；⑤终账四断言：
/// err 全 0 / done 全满（n=320 三面钉）/ `allocated_pages()` == 基线
/// （水位恒等——churn 帧全还，Relaxed 纪律同 churn 终账）/ sw0 与 sw1
/// 均严格增（双核参与证——master+root 家核切、写者 CPU1 切）。one-shot：
/// `ALLOC ok n=` 后 exit_current。
extern "C" fn task_alloc(arg: usize) -> ! {
    use crate::abi_gen::NR_VMO_WRITE;
    use crate::user::user_allocst_code;
    // 先等 boot 演示面的 ai_demo 收尾，再做 boot 沉降（两道序：时敏断言不同场，
    // 噪声帧不进对账窗）。
    wait_ai_demo_done(arg, ALLOC_EV_BIT, b"alloc");
    // boot 沉降：gate spawn 于 boot 尾窗（sched::init 后、enable_irq 前），
    // 但 F/rt/S2b 演示与常驻面（echod/svcmgr/par_probe）在 gate on 后仍在
    // 初始化分配——基线快照前须等系统态沉降（水位连续 `SETTLE_STABLE` 读相等；
    // 60s 帽 TCG 覆盖演示面完跑）。S-5b 二跑实证跳过此步则 boot 噪声帧混入对账窗。
    // 稳定判据 2026-11-25 收紧：旧判据「连续两读相等」（100 毫秒）在 boot 期两波
    // 帧分配之间的空当里就满足——仪表实测 gate on 后约 160 到 330 毫秒处水位有
    // 150 毫秒不动，随后 boot 舰队各带约 63 帧进来，风暴窗撞上一波即越 64 带
    //（Δ66 与 Δ126 的来源）；连读一秒之后窗内噪声回到几帧量级。
    const SETTLE_STABLE: usize = 20;
    {
        use berry_sched::WakeReason;
        let step = berry_hal_aarch64::timer::cntfrq() / 20;
        let t0 = berry_hal_aarch64::timer::cntvct();
        let cap = 60 * berry_hal_aarch64::timer::cntfrq();
        let (mut last, mut stable) = (usize::MAX, 0);
        while stable < SETTLE_STABLE {
            berry_hal_aarch64::kern_lock::klock_enter();
            let deadline = berry_hal_aarch64::timer::cntvct() + step;
            let r = berry_sched::block_current(arg, ALLOC_EV_BIT, deadline);
            berry_hal_aarch64::kern_lock::klock_exit();
            assert!(r == WakeReason::Timeout, "alloc: 沉降等待醒因非 Timeout");
            let p = mm::allocated_pages();
            if p == last {
                stable += 1;
            } else {
                stable = 0;
                last = p;
            }
            if berry_hal_aarch64::timer::cntvct().wrapping_sub(t0) > cap {
                // 没沉降临起舰队：留一行在案——随后的越带断言若红，先看有没有这一行。
                berry_hal_aarch64::kern_lock::with_print_lock(|| {
                    berry_hal_aarch64::uart_puts(b"alloc: settle cap hit (60s), pages=");
                    berry_hal_aarch64::uart_put_dec(last as u64);
                    berry_hal_aarch64::uart_puts(b"\n");
                });
                break;
            }
        }
    }
    let budget = 8 * berry_hal_aarch64::timer::cntfrq();
    let (_hp, _hv, hd) = storm_spawn_fleet("A", user_allocst_code(), STORM_WRITER_N, 0);
    // ② 基线：水位（fleet 帧已在——flag 门保证）+ per-CPU sw（写者已
    // thread_start，park 自旋不占内核态面）。
    let pages_base = mm::allocated_pages();
    let contended_base = mm::alloc_contended();
    let (sw0_b, sw1_b, _, _) = berry_hal_aarch64::smp::sw_park_readout();
    // ③ 放行。
    let one: u8 = 1;
    assert_eq!(
        svc6(
            NR_VMO_WRITE as u64, hd as u64,
            core::ptr::addr_of!(one) as u64, 0, 1, 0, 0,
        ),
        0,
        "alloc: vmo_write[flag]"
    );
    // ④ 就绪收割（READY 槽——二次放行形）：全员轮毕 + park 自旋于第二
    // 放行位 = **真静默窗**（churn 帧全在册、进程未收口——drain 洗不掉）。
    let (errs, readies) = storm_poll(arg, ALLOC_EV_BIT, hd, budget, STORM_WIN_READY,
                                      STORM_PARTICIPANTS, STORM_ROUNDS);
    assert_eq!(errs, 0, "alloc: churn err {errs}（svc 非零——handles/帧面）");
    assert_eq!(readies, STORM_PARTICIPANTS as u64,
               "alloc: 就绪 {readies} != {}（早断/超时面）", STORM_PARTICIPANTS);
    // ⑤ 静默窗终账（S-5b 变异标定 ALLOC-1 实证修正：worker thread_exit →
    // 末线程收口 drain 子表 → 泄漏 VMO 全关帧全还——旧位（join 后）终账
    // 被 drain 洗成恒过；真静默窗内 churn 帧全在册，带宽断言才有活性）。
    // 水位断言 = **带宽口径**：SMP EL0 形态全局水位无干净窗（常驻面 ±几帧
    // 波动 = 噪声底；S-5b 三跑实证），对账主信号 = churn 帧全泄（320 轮
    // × 1 帧 = ±320 量级）——带宽 64 = 常驻波动余量，主信号裕度 5×。
    let pages_end = mm::allocated_pages() as i64;
    let delta = pages_end - pages_base as i64;
    assert!(
        delta.abs() <= 64,
        "alloc: 水位越带（base {pages_base} -> end {pages_end}，Δ{delta} ——\
         churn 帧泄漏主信号为 ±320 量级，越 64 带 = 泄漏或多还面）"
    );
    let (sw0_e, sw1_e, _, _) = berry_hal_aarch64::smp::sw_park_readout();
    // 双核参与证 = 合计式：per-CPU sw 零前进在「满载荷独占核」是物理
    // 正常态（root 纯 EL0 churn——svc 进出不计任务切换、rq 空无抢占对象；
    // S-5b 全相跑实证：沉降帽跑满后 CPU0 只剩 root 自旋 → sw0 恒平）。
    // 写者落核交给放置启发式（K=2 读两环长度，本相不钉舰队放置目标）：
    // 双核各跑载荷是常态，不是结构证——两环倒挂时整批写者会落本核，本相的
    // 断言是合计式，照样成立。dones 全满 + sw 合计涨 = 窗内调度器活着
    //（master 的 block/醒节拍必涨其所在核）。
    assert!(sw0_e + sw1_e > sw0_b + sw1_b,
            "alloc: sw 合计零前进（b {}+{} e {}+{}——调度器停摆面）",
            sw0_b, sw1_b, sw0_e, sw1_e);
    // ⑥ 二次放行（flag 页 +8）：全员退（末线程收口 drain——帧归还属
    // 进程生命周期正确语义，非断言面）+ 终账完成轮数。
    let one8: u8 = 1;
    assert_eq!(
        svc6(
            NR_VMO_WRITE as u64, hd as u64,
            core::ptr::addr_of!(one8) as u64, 8, 1, 0, 0,
        ),
        0,
        "alloc: vmo_write[flag2]"
    );
    let mut dones = 0u64;
    for i in 0..STORM_PARTICIPANTS {
        dones += storm_win_read(hd, i, STORM_WIN_DONE);
    }
    assert_eq!(dones, (STORM_ROUNDS * STORM_PARTICIPANTS) as u64,
               "alloc: 完成轮数 {dones} != 320");
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"ALLOC ok n=");
        berry_hal_aarch64::uart_put_dec(dones);
        // alloc_c = 风暴窗内 ALLOC_LOCK 外层 CAS 失败次数（基线快照之后的增量——双核
        // 争用的观测面；单核恒 0）。行尾追加——smoke-smp 相 6 的判定取 n= 子串，不看行尾。
        berry_hal_aarch64::uart_puts(b" alloc_c=");
        berry_hal_aarch64::uart_put_dec(mm::alloc_contended() - contended_base);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    berry_sched::exit_current()
}

/// S-5b 相 7（smoke-smp `ht` 门）：双核 EL0 HandleTable 风暴压测验收。
/// 载荷 = 同 fleet 形态换 event 风暴（`__user_htst`：每轮 event_create→
/// object_signal→handle_close）。**被打的共享结构 = 子进程 handle 表**
/// （单进程五线程跨两核共用一表，SVC_CLASS_SQ_RQ_TABLE 锁竞争面——与
/// 相 6 的 per-worker 独立 churn 不同维度）。**二次放行形**（S-5b 变异
/// 标定 HT-1 实证修正）：worker 轮毕后不直退——就绪位自宣（win+0x94）
/// + park 自旋第二放行位（flag 页+8）→ master 就绪收割后在**真静默窗**
/// 走查（表操作全停且进程未收口——join 后旧位被末线程 drain 恒清，
/// 恒真断言无活性）→ 二次放行全员退 → 终账。静默点双走查（S-5a
/// integrity_check 调用契约）：①风暴前（线程 park 自旋中，子表出生为
/// 空——fleet svc 全落 master 表）+ ②真静默窗（全员就绪 parked）——两点
/// 均须 `integrity_check() == Ok(0)` 且 `used_count() == 0`（风暴
/// create/close 对消终态）。终账同相 6（err/done/双核 sw）。`HT ok n=`
/// 后 exit_current。
extern "C" fn task_ht(arg: usize) -> ! {
    use crate::abi_gen::NR_VMO_WRITE;
    use crate::handle::ObjType;
    use crate::user::user_htst_code;
    // 先等 boot 演示面的 ai_demo 收尾再起舰队（时敏断言不得与满载荷舰队同场）。
    wait_ai_demo_done(arg, HT_EV_BIT, b"ht");
    let budget = 8 * berry_hal_aarch64::timer::cntfrq();
    let (hp, _hv, hd) = storm_spawn_fleet("H", user_htst_code(), STORM_WRITER_N, 0);
    // 子表可达面：master 表的 process handle → KernelObj::Process → .ht。
    // SAFETY: current_tag = spawn_with_tag 合同钉死的本任务私有表（非 0）；
    // 本任务执行流内独占（svc 串行于自身），走查窗在静默点（见上）。
    let t: &mut crate::handle::HandleTable =
        unsafe { &mut *(berry_sched::current_tag() as *mut crate::handle::HandleTable) };
    let child = {
        let (oref, _) = t
            .get_raw(hp, ObjType::Process, 0)
            .expect("ht: 取子 Process");
        // SAFETY: get_raw 已三门控（在表、类型 Process）；NonNull 指向表内
        // ObjRef（handle 持有钉住存活——tlbs_round Drop 臂同论证）。
        let objref: &crate::handle::ObjRef = unsafe { oref.as_ref() };
        objref.obj.as_process().expect("ht: 类型面意外")
    };
    // 静默点①：风暴前（park 自旋中）。
    berry_hal_aarch64::kern_lock::klock_enter();
    assert_eq!(child.ht.integrity_check(), Ok(0), "ht: 风暴前走查非 Ok(0)");
    assert_eq!(child.ht.used_count(), 0, "ht: 风暴前子表非空");
    berry_hal_aarch64::kern_lock::klock_exit();
    // 放行 + 轮询收割（同相 6）。
    let (sw0_b, sw1_b, _, _) = berry_hal_aarch64::smp::sw_park_readout();
    let one: u8 = 1;
    assert_eq!(
        svc6(
            NR_VMO_WRITE as u64, hd as u64,
            core::ptr::addr_of!(one) as u64, 0, 1, 0, 0,
        ),
        0,
        "ht: vmo_write[flag]"
    );
    // 就绪收割（READY 槽）：全员到 3: 段（轮毕 + 就绪位自宣 + park 自旋
    // 于第二放行位）——**真静默窗**：表操作全停（末次 close 毕）、进程未
    // 收口（无人 thread_exit——drain 不发生）。
    let (errs, readies) = storm_poll(arg, HT_EV_BIT, hd, budget, STORM_WIN_READY,
                                      STORM_PARTICIPANTS, STORM_ROUNDS);
    assert_eq!(errs, 0, "ht: 风暴 err {errs}（svc 非零）");
    assert_eq!(readies, STORM_PARTICIPANTS as u64,
               "ht: 就绪 {readies} != {}（早断/超时面）", STORM_PARTICIPANTS);
    // 静默点②（真静默窗）：走查 + 空表断言（风暴 create/close 对消终态；
    // join 后旧位已被末线程收口 drain 恒清——S-5b 变异标定 HT-1 实证，
    // 断言移此才有活性）。
    berry_hal_aarch64::kern_lock::klock_enter();
    assert_eq!(child.ht.integrity_check(), Ok(0),
               "ht: 静默窗走查非 Ok(0)（残留态/UAF 面——竞态真病灶）");
    assert_eq!(child.ht.used_count(), 0, "ht: 静默窗子表非空（close 漏）");
    berry_hal_aarch64::kern_lock::klock_exit();
    // 二次放行（flag 页 +8）：全员 thread_exit（末线程触发收口 drain——
    // 此后表归零属进程生命周期正确语义，非断言面）。
    let one8: u8 = 1;
    assert_eq!(
        svc6(
            NR_VMO_WRITE as u64, hd as u64,
            core::ptr::addr_of!(one8) as u64, 8, 1, 0, 0,
        ),
        0,
        "ht: vmo_write[flag2]"
    );
    // 终账完成轮数 = 手动 Σ DONE 槽（worker 退出与读窗竞速无关——
    // 0x90 轮满即写，退出不改）。
    let mut dones = 0u64;
    for i in 0..STORM_PARTICIPANTS {
        dones += storm_win_read(hd, i, STORM_WIN_DONE);
    }
    assert_eq!(dones, (STORM_ROUNDS * STORM_PARTICIPANTS) as u64,
               "ht: 完成轮数 {dones} != 320");
    let (sw0_e, sw1_e, _, _) = berry_hal_aarch64::smp::sw_park_readout();
    // 同相 6 合计式（per-CPU 满载荷独占核零前进是物理正常态）。
    assert!(sw0_e + sw1_e > sw0_b + sw1_b,
            "ht: sw 合计零前进（b {}+{} e {}+{}）", sw0_b, sw1_b, sw0_e, sw1_e);
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"HT ok n=");
        berry_hal_aarch64::uart_put_dec(dones);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    berry_sched::exit_current()
}

/// S-5c 相 8（smoke-smp `pp` 门）：双核 channel ping-pong 压测验收。
/// 载荷 = 单进程双线程（root A 家核 + B 写者钉到对核〔舰队放置目标，
/// `fleet_spawn`〕——`__user_pp` arg 分流单模板，fleet writer_n=1 形）：A channel_create 两
/// 端点、端点 1 经 data 窗口中继 B 窗 0xA0（跨核 handle 传递桥——v1 无
/// IPC-for-handles），N=320 轮严格交替 send/recv——**双向序号逐轮验**
/// （零丢失/零乱序/零重复对账）。与相 6/7 的关键形态差：**无 go-flag/
/// 二次放行**——断言面 = 窗口槽值（master 持 data VMO handle 直读；进程
/// 收口 drain 清的是子表 handle，洗不掉窗口页——S-5b「join 后恒真洞」
/// 不适用），DONE 收满即线程自退。终账四断言：err 全 0 / DONE 合计
/// 2N / a=b=320（三面钉）/ sw 合计式参与证（同相 6/7）。`PP ok a= b=`
/// 后 exit_current。
extern "C" fn task_pp(arg: usize) -> ! {
    use crate::user::user_pp_code;
    // 先等 boot 演示面的 ai_demo 收尾再起舰队（时敏断言不得与满载荷舰队同场）。
    wait_ai_demo_done(arg, PP_EV_BIT, b"pp");
    let budget = 8 * berry_hal_aarch64::timer::cntfrq();
    // 写者钉到对核：两边等对端都是 recv 就地自旋，同核时一轮要两个片（每片
    // 100ms），对核又偷不走它时 8 秒预算跑不完 320 轮——B 在对核是这一相预算的
    // 前提，不是被测的性质（雷册 §A177）。
    let (_hp, _hv, hd) = fleet_spawn("pp", 1, || storm_spawn_fleet("P", user_pp_code(), 1, 1));
    let (sw0_b, sw1_b, _, _) = berry_hal_aarch64::smp::sw_park_readout();
    // DONE 面直收（a+b 满值 2N；err>0 早断——任一侧早退则对侧卡 EAGAIN
    // 自旋，errs 非零即红不挂死——超时兜底 = assert fail-loud）。
    let (errs, dones) = storm_poll(arg, PP_EV_BIT, hd, budget, STORM_WIN_DONE, 2, PP_ROUNDS);
    assert_eq!(errs, 0, "pp: 载荷 err {errs}（svc 非零/序号错序面）");
    assert_eq!(dones, (2 * PP_ROUNDS) as u64,
               "pp: 完成 {dones} != {}（早断/超时面）", 2 * PP_ROUNDS);
    // 双面分账：a = A 窗（发送+验回声满轮）/ b = B 窗（收+验序满轮）。
    let a = storm_win_read(hd, 0, STORM_WIN_DONE);
    let b = storm_win_read(hd, 1, STORM_WIN_DONE);
    assert_eq!(a, PP_ROUNDS as u64, "pp: A 面 {a} != {}（A 侧缺轮）", PP_ROUNDS);
    assert_eq!(b, PP_ROUNDS as u64, "pp: B 面 {b} != {}（B 侧缺轮——丢消息面）",
               PP_ROUNDS);
    let (sw0_e, sw1_e, _, _) = berry_hal_aarch64::smp::sw_park_readout();
    // 合计式同相 6/7（per-CPU 满载荷独占核零前进是物理正常态；B 落对核由
    // 舰队放置目标构造，a/b 双满在 8 秒预算内是它的结果）。
    assert!(sw0_e + sw1_e > sw0_b + sw1_b,
            "pp: sw 合计零前进（b {}+{} e {}+{}——调度器停摆面）",
            sw0_b, sw1_b, sw0_e, sw1_e);
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"PP ok a=");
        berry_hal_aarch64::uart_put_dec(a);
        berry_hal_aarch64::uart_puts(b" b=");
        berry_hal_aarch64::uart_put_dec(b);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    berry_sched::exit_current()
}

// ---- 相 9：TLDUEL——F0-3 对飞自解确定性验证（smoke-smp `tlbduel` 门）----

/// TLDUEL 握手面（一次 boot 只跑一轮，初值全假）。`TLDUEL_REQ` = root 请
/// 副核 park 环入场的一次性令牌（root 置位、副核消费即清——park 环每 pass
/// 都查，不清即每 pass 重入）。`TLDUEL_READY` = 本核已关中断就位：两核互见
/// 之后才广播——任一核的 SGI #2 到达时对核必已关中断、只能 pending，对飞
/// 形态由此确定（先广播后握手的写法下，先发者的 SGI 会被尚未关中断的对核
/// 走 IRQ 路即收，自解归零，结果随两核时序漂移）。`TLDUEL_WAIT` = 本核已
/// 广播：两核互见之后才进等待点——任一核入等待环时对核的 `REQ_PENDING` 必
/// 已落下。`TLDUEL_GO` = root 已取 tx/acks 基线：基线取在两核都已关中断
/// 之后（互见 READY 之后），副核见到它才广播——两次广播必然都落在基线
/// 之后、都入窗（基线取在就位之前，副核关中断前的 shootdown 会记进窗内
/// 增量；取在就位之后而副核不等它，副核的广播可能抢在基线之前）。
/// `TLDUEL_SEC_DONE` = 副核臂体的等待环走毕；`TLDUEL_RELEASE` =
/// root 取数已毕、副核可解蔽返回——副核在这两面之间继续关中断原地等（不
/// 自行回 park 环）：取数窗由此**结构性**封闭在「两核都关中断」内，窗内回执
/// 只可能来自自解一路；若让副核走毕即解蔽，它下一圈 park 环就投递 pending
/// 的 SGI #2，宿主争用下这次 IRQ 路回执可能抢在 root 读数之前落——等值
/// 断言就成了竞速标记。
static TLDUEL_REQ: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static TLDUEL_READY: [core::sync::atomic::AtomicBool; 2] = [
    core::sync::atomic::AtomicBool::new(false),
    core::sync::atomic::AtomicBool::new(false),
];
static TLDUEL_WAIT: [core::sync::atomic::AtomicBool; 2] = [
    core::sync::atomic::AtomicBool::new(false),
    core::sync::atomic::AtomicBool::new(false),
];
static TLDUEL_GO: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static TLDUEL_SEC_DONE: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
static TLDUEL_RELEASE: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// TLDUEL 握手自旋上限（圈数——量 guest 自身推进而非墙钟：宿主争用下墙钟
/// 帽会被动翻车，圈数帽只在本核真转满才到；与 tlbshoot 回执探针同量级，
/// TCG 下秒级，远超 park 环一次醒的 µs-ms 级）。
const TLDUEL_SPIN_CAP: u32 = 400_000_000;

/// TLDUEL 有界自旋等待（两核臂体共用）：条件转满 `TLDUEL_SPIN_CAP` 圈仍不
/// 成立即 panic 自报核号与所等项——臂内一切等待由此有界，楔死不静默。
fn tlduel_spin_until(what: &str, ok: impl Fn() -> bool) {
    let cap = TLDUEL_SPIN_CAP;
    let mut spins: u32 = 0;
    while !ok() {
        spins = spins.wrapping_add(1);
        assert!(
            spins < cap,
            "tlduel: 核{} 等对核 {what} 超时（{cap} 圈）——对核未按序入场或已停摆",
            berry_hal_aarch64::smp::cpu_id()
        );
        core::hint::spin_loop();
    }
}

/// TLDUEL 副核半边（[`secondary_main`] park 环顶消费到 `TLDUEL_REQ` 后调用；
/// park 上下文直跑——非调度语义 Task）。调用语境合同：PSTATE.I=1（park 环
/// 屏蔽窗）+ 零锁持有（上一 pass 的结构窗已闭）——与
/// `tlbshoot::sched_exit_check`「等待点必须零锁」相容。
///
/// 为什么不是「spread 到 CPU1 的写者任务」：调度器不让无表内核任务上
/// 副核——放置路由对它恒 CPU0、唤醒迁核与跨核偷取都要求有地址空间、入环位
/// 有结构断言（sched.rs `place`/`eas_wake_pick`/`try_steal_one`/
/// `enqueue_with_kick`）；而 EL0
/// 写者调不到 `broadcast`/`sched_exit_check`（无对应 syscall；SVC 派发尾的
/// 等待点前也插不进关中断握手）。park 环是副核唯一零锁、关中断、可由主核
/// 编程进入的内核态入口。
///
/// 序（两核同序，root 半边见 [`task_tlduel`]）：置 READY → 等对核 READY →
/// 等 root `GO`（它已取基线）→ `dsb ish` + `broadcast` → 置 WAIT → 等对核 WAIT → 入会合语境 +
/// `sched_exit_check` + 出语境 → 复位 WAIT → 置 `SEC_DONE` → 等 root
/// `RELEASE`（封取数窗，见握手面注）→ 返回 park 环（pending 的 SGI #2 此后
/// 才在下一圈解蔽窗投递）。会合语境只包住本臂自己的等待环（关中断窗内置位
/// 与清零——见 `tlbshoot` 模块 `DUEL_CTX` 头注）。
/// `sched_exit_check` 之后两核都在关中断下等对方回执：没有 F0-3 自解即双双
/// 停在 `wait_pending` 的 4 亿圈探针上 panic（回执等待楔死），有则各自就地
/// 自解放行。**本臂不改页表**——只借广播机制构造对飞；`dsb ish` 纯为保
/// `broadcast` 调用合同（「页表改毕 + dsb ish 已做」）之形。
fn tlduel_sec_half() {
    use core::sync::atomic::Ordering;
    let [ready0, ready1] = &TLDUEL_READY;
    let [wait0, wait1] = &TLDUEL_WAIT;
    ready1.store(true, Ordering::Release);
    tlduel_spin_until("READY", || ready0.load(Ordering::Acquire));
    // root 取完基线才广播——两次广播都落在基线之后（握手面 `TLDUEL_GO` 注）。
    tlduel_spin_until("GO", || TLDUEL_GO.load(Ordering::Acquire));
    // SAFETY: 屏障指令（dsb ish）——不访存不触外设；EL1。无页表改动，仅保
    // broadcast 调用合同之形（见函数注）。
    unsafe { core::arch::asm!("dsb ish", options(nostack, preserves_flags)) };
    berry_hal_aarch64::tlbshoot::broadcast();
    wait1.store(true, Ordering::Release);
    tlduel_spin_until("WAIT", || wait0.load(Ordering::Acquire));
    berry_hal_aarch64::tlbshoot::duel_ctx_enter();
    berry_hal_aarch64::tlbshoot::sched_exit_check();
    berry_hal_aarch64::tlbshoot::duel_ctx_exit();
    wait1.store(false, Ordering::Release);
    TLDUEL_SEC_DONE.store(true, Ordering::Release);
    // 关中断原地等 root 取数毕——在它放行前解蔽即把 IRQ 路回执漏进读数窗。
    tlduel_spin_until("RELEASE", || TLDUEL_RELEASE.load(Ordering::Acquire));
}

/// tlbshoot 观测字段拼行（G43 整行单 PRINT_LOCK 窗内的尾段——调用方已在
/// `with_print_lock` 闭包内）：行尾追加 ` self=a,b duel=c,d tx=n acks=x,y`
///（a/b = 两核自解次数，c/d = 两核对飞自解次数，tx = SGI #2 实发送总数，
/// x/y = 两核回执计数——后两者是单次 boot 内单调的绝对值）。字段全部追加
/// 在既有格式面之后：smoke-smp 只从 PAR 行取 ` d1=`、从 ok 行按前缀与 `n=`
/// 取数，尾段不进任何现有解析。零自解 ≠ 接线坏，只证明该 boot 没遇到对飞。
fn tlbshoot_obs_fields() {
    use berry_hal_aarch64::tlbshoot;
    let [(s0, d0), (s1, d1)] = tlbshoot::self_resolve_counts();
    let (a0, a1) = (tlbshoot::ack_count(0), tlbshoot::ack_count(1));
    berry_hal_aarch64::uart_puts(b" self=");
    berry_hal_aarch64::uart_put_dec(s0 as u64);
    berry_hal_aarch64::uart_puts(b",");
    berry_hal_aarch64::uart_put_dec(s1 as u64);
    berry_hal_aarch64::uart_puts(b" duel=");
    berry_hal_aarch64::uart_put_dec(d0 as u64);
    berry_hal_aarch64::uart_puts(b",");
    berry_hal_aarch64::uart_put_dec(d1 as u64);
    berry_hal_aarch64::uart_puts(b" tx=");
    berry_hal_aarch64::uart_put_dec(tlbshoot::tx_count() as u64);
    berry_hal_aarch64::uart_puts(b" acks=");
    berry_hal_aarch64::uart_put_dec(a0 as u64);
    berry_hal_aarch64::uart_puts(b",");
    berry_hal_aarch64::uart_put_dec(a1 as u64);
}

/// 相 9（smoke-smp `tlbduel` 门）：F0-3 对飞自解确定性验证——root 半边
///（prio 8，私有表，one-shot）。
///
/// 序：①关中断（`irq_save` 快照待恢复）+ 置入场令牌 + SGI 戳醒副核 park
/// 环（深 park 的副核只认中断醒；令牌先于 SGI 置位，故副核醒后必至少再过
/// 一圈 park 环顶、必见令牌）；②置 READY、等副核 READY、取 tx/acks 基线、置 `GO`（两核都已关中断之后才取基线，副核见到 `GO` 才广播）；③`dsb ish` +
/// `broadcast`、置 WAIT、等副核 WAIT；④入会合语境 + `sched_exit_check` 进
/// 等待环（会合放行后两核各自就地自解）+ 出语境；⑤取数 → 置 `RELEASE` →
/// 等副核 `SEC_DONE` → `irq_restore`（此前 pending 的 SGI #2 此刻才投递，
/// 走 IRQ 收端路，不入自解计数）。为什么先关中断再广播：等待闩是
/// per-CPU 面，同核他任务的派发尾会代收——关中断后本核再无任务切换，闩的
/// 消费者只能是本臂。会合语境闩只在④的关中断窗内置位（per-CPU——见
/// `tlbshoot` 模块 `DUEL_CTX` 头注），对核的生产等待者不入会合。取数窗
/// 结构性封闭：本核关中断直到 `irq_restore`，副核关中断直到见到
/// `RELEASE`——窗内回执只可能经自解一路推进，tx/acks 的等值断言不是竞速
/// 标记。
///
/// 断言（各条守住的性质见行注）；全过打 `TLDUEL ok self=a,b duel=c,d tx=n
/// acks=x,y` 恰一次后 `exit_current`。tx 与 acks 是窗内增量，self/duel 是
/// 累计值（本臂是该 boot 内唯一的确定性对飞源；窗前相 1/2 的自然对飞计入
/// 累计值，故累计值判下限、窗内增量判等值）。
extern "C" fn task_tlduel(_arg: usize) -> ! {
    use berry_hal_aarch64::tlbshoot;
    use core::sync::atomic::Ordering;
    let [ready0, ready1] = &TLDUEL_READY;
    let [wait0, wait1] = &TLDUEL_WAIT;
    let daif = berry_hal_aarch64::irq_save();
    berry_hal_aarch64::disable_irq();
    TLDUEL_REQ.store(true, Ordering::Release);
    // SAFETY: MMIO 写 GICD_SGIR（SGI 生成寄存器，整字写钉板）——发送不等收、
    // 无锁零分配；目标 = 副核位图（bit1 = CPU1，smp.rs bringup probe 同款）。
    // 副核侧该 SGI 只计数不派发（on_sgi_resched 对副核早退），醒即回 park
    // 环顶。
    unsafe {
        berry_hal_aarch64::gic::send_sgi(
            berry_hal_aarch64::gic::SGI_RESCHEDULE,
            berry_hal_aarch64::gic::SgiTarget::List(0b10),
        )
    };
    // ② 就位 + 等副核关中断就位。
    ready0.store(true, Ordering::Release);
    tlduel_spin_until("READY", || ready1.load(Ordering::Acquire));
    // tx/acks 取数基线：取在两核都已关中断之后、两次广播之前——基线到取数
    // 之间副核不可能再发第三个广播或走 IRQ 收端路。基线若取在就位之前，
    // 副核关中断前的任何一次 shootdown 都会记进窗内增量（相 9 现行 boot
    // 副核只在 park 环、到不了这一步——这里是把前提做成结构而非依赖时序）。
    let (tx0, ack0_base, ack1_base) =
        (tlbshoot::tx_count(), tlbshoot::ack_count(0), tlbshoot::ack_count(1));
    TLDUEL_GO.store(true, Ordering::Release);
    // SAFETY: 屏障指令（dsb ish）——不访存不触外设；EL1。无页表改动，仅保
    // broadcast 调用合同之形（见函数注）。
    unsafe { core::arch::asm!("dsb ish", options(nostack, preserves_flags)) };
    tlbshoot::broadcast();
    // ③ 已广播 + 等副核已广播 → 进等待点。
    wait0.store(true, Ordering::Release);
    tlduel_spin_until("WAIT", || wait1.load(Ordering::Acquire));
    // 取数基线：此刻两核都已关中断、都已广播——到 `RELEASE` 为止两核上再无
    // 他任务，自解/对飞计数的窗内增量只可能来自下面两次等待环。
    let [(s0b, d0b), (s1b, d1b)] = tlbshoot::self_resolve_counts();
    tlbshoot::duel_ctx_enter();
    tlbshoot::sched_exit_check();
    tlbshoot::duel_ctx_exit();
    wait0.store(false, Ordering::Release);
    // 取数窗：本核等待谓词已成立 = 对核自解已毕，对核计数是终值。
    let [(s0, d0), (s1, d1)] = tlbshoot::self_resolve_counts();
    let timeouts = tlbshoot::duel_sync_timeouts();
    let tx = tlbshoot::tx_count().wrapping_sub(tx0);
    let (ack0, ack1) = (
        tlbshoot::ack_count(0).wrapping_sub(ack0_base),
        tlbshoot::ack_count(1).wrapping_sub(ack1_base),
    );
    // ⑤ 放行副核（先于等它——副核在 RELEASE 上等，反序即互等）→ 等它臂体
    // 走毕 → 解除会合 → 恢复 IRQ。
    TLDUEL_RELEASE.store(true, Ordering::Release);
    tlduel_spin_until("DONE", || TLDUEL_SEC_DONE.load(Ordering::Acquire));
    berry_hal_aarch64::irq_restore(daif);

    let self_sum = s0 as u64 + s1 as u64;
    let duel_sum = d0 as u64 + d1 as u64;
    // 会合零超时：守住「两核确在互见后才自解」——对飞计数可信的前提。破坏
    // 形态 = 对核在会合上限内没入环（入场令牌没被消费、握手断链、或窗内
    // 混入第三个等待者把会合配错对）：本条红，self/duel 读数不再可信。
    assert!(timeouts == 0,
            "tlduel: 会合超时 {timeouts} 次（对核未入等待环——self/duel 读数不可信；\
             self={s0},{s1} duel={d0},{d1}）");
    // 自解之和 ≥ 1：守住「F0-3 自解分支真被走到」。破坏形态 = 自解改成绕开
    // 该分支的旁路（计数点落空）——此处红；若自解整个缺失，两核楔死，
    // 走不到本断言，红在 4 亿圈回执探针的 panic（变异标定：注掉 wait_pending
    // 的 REQ_PENDING 自解分支即此形态）。判下限不判等值。
    assert!(self_sum >= 1,
            "tlduel: 自解之和 {self_sum} < 1（self={s0},{s1} duel={d0},{d1} tx={tx}）\
             ——对飞已放行但自解分支零计数：计数点被旁路");
    // 对飞自解之和 ≥ 1：守住「真对飞（双等）被观测到」。破坏形态 = 握手序
    // 回退成先广播后关中断（对核走 IRQ 路即收，自解归零）或会合失效——本条
    // 红。累计值判下限（窗前相 1/2 的自然对飞计入累计值，不保证为 0）；窗内
    // 增量另判等值（见回执断言之后的一条）。
    assert!(duel_sum >= 1,
            "tlduel: 对飞自解之和 {duel_sum} < 1（self={s0},{s1} duel={d0},{d1} tx={tx}）\
             ——两核未同时在等待环内自解：握手序或会合闩破损");
    // 窗内 SGI #2 恰两发：守住「两核各广播恰一次、窗内无第三个广播源」。
    // 破坏形态 = broadcast 被 par_enabled 短路（实发 0）或窗内混入他人广播
    //（关中断失效 / 副核不在 park 态）。
    assert!(tx == 2,
            "tlduel: 窗内 SGI #2 实发 {tx} != 2（self={s0},{s1} duel={d0},{d1}）\
             ——广播被短路或窗内混入第三源");
    // 窗内两核回执各恰一次：守住「回执只经自解一路推进——IRQ 收端路被关
    // 中断挡在窗外」。破坏形态 = 任一核在窗内解蔽（对核臂体提前返回、或
    // irq_restore 早于取数）——该核回执多一次，本条红。
    assert!(ack0 == 1 && ack1 == 1,
            "tlduel: 窗内回执增量 acks={ack0},{ack1} != 1,1（self={s0},{s1} \
             duel={d0},{d1} tx={tx}）——IRQ 收端路混入读数窗");
    // 窗内自解与对飞自解增量两核各恰一次：守住「会合把入环做成栅障 + 入环
    // 前先取本核待办」——两核各自就地自解恰一次，且各自自解时对核都在等待
    // 环内。破坏形态 = 后入环者因回执已到而整环跳过（不自解不回执）：先入
    // 环者等不到回执，红在 4 亿圈回执探针的 panic，走不到本断言；本断言守
    // 的是「都放行了但某一核多解、或少记一次对飞」的计数面。判等值不判
    // 下限——两核关中断，窗内没有第三个等待者，下限判据会放过「自解之和
    // 恰 1」这种读数。
    let (ds0, ds1, dd0, dd1) = (s0 - s0b, s1 - s1b, d0 - d0b, d1 - d1b);
    assert!(ds0 == 1 && ds1 == 1 && dd0 == 1 && dd1 == 1,
            "tlduel: 窗内自解增量 self=+{ds0},+{ds1} duel=+{dd0},+{dd1} != 各 +1\
             （tx={tx} acks={ack0},{ack1}）——会合或待办预取失效");
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"TLDUEL ok self=");
        berry_hal_aarch64::uart_put_dec(s0 as u64);
        berry_hal_aarch64::uart_puts(b",");
        berry_hal_aarch64::uart_put_dec(s1 as u64);
        berry_hal_aarch64::uart_puts(b" duel=");
        berry_hal_aarch64::uart_put_dec(d0 as u64);
        berry_hal_aarch64::uart_puts(b",");
        berry_hal_aarch64::uart_put_dec(d1 as u64);
        berry_hal_aarch64::uart_puts(b" tx=");
        berry_hal_aarch64::uart_put_dec(tx as u64);
        berry_hal_aarch64::uart_puts(b" acks=");
        berry_hal_aarch64::uart_put_dec(ack0 as u64);
        berry_hal_aarch64::uart_puts(b",");
        berry_hal_aarch64::uart_put_dec(ack1 as u64);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    berry_sched::exit_current()
}

/// S-5d soakload master（fw_cfg `opt/berry/soakload` 门控）：spawn 永续
/// churn 舰队（root 家核 + `SOAKLOAD_WRITER_N` 写者钉到对核——
/// storm_spawn_fleet 复用；data VMO 仅作窗口/sp 布局，无 go-flag/DONE 面）
/// 后**常驻不退**——master 表持有舰队三 handle（进程/Vmar/data VMO）=
/// 载荷进程生命周期锚（master 退 = 表 drain 关进程 handle = 舰队连坐死，
/// 「常驻载荷」合同破坏）。`SOAKLOAD fleet on n=` 自证行打在舰队真 spawn
/// 之后（行在 ⟺ 载荷在打）；随后 arm churn 计数（S-5e M1：vmo_create 成功
/// 面计数 → 心跳 v2.1 churn=——svc 恒败/gen 顶格/写者被杀即冻红）。永睡形：
/// 1h 死线轮转 block（醒因必 Timeout——哑 Event 无人 signal，soakmon 同款
/// 契约）；boot 期一次性 spawn 链（~10 svc）后零内核态足迹。
extern "C" fn task_soakload(arg: usize) -> ! {
    use berry_sched::WakeReason;
    use crate::user::user_soakload_code;
    // 舰队是 prio 0 常驻载荷（同上四个 master），起舰队前同样先等 ai_demo 收尾。
    wait_ai_demo_done(arg, SOAKLOAD_EV_BIT, b"soakload");
    // 写者钉到对核：soak 的主判是每拍对核切换数的下限，量的是对核在满载——
    // 写者落在对核是前置条件，不是被测的性质（雷册 §A177）。
    let (_hp, _hv, _hd) = fleet_spawn(
        "soakload",
        SOAKLOAD_WRITER_N,
        || storm_spawn_fleet("L", user_soakload_code(), SOAKLOAD_WRITER_N, 1),
    );
    crate::syscall::soakload_churn_arm();
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"SOAKLOAD fleet on n=");
        berry_hal_aarch64::uart_put_dec((1 + SOAKLOAD_WRITER_N) as u64);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    let hour = 3600 * berry_hal_aarch64::timer::cntfrq();
    loop {
        berry_hal_aarch64::kern_lock::klock_enter();
        let deadline = berry_hal_aarch64::timer::cntvct() + hour;
        let r = berry_sched::block_current(arg, SOAKLOAD_EV_BIT, deadline);
        berry_hal_aarch64::kern_lock::klock_exit();
        assert!(r == WakeReason::Timeout,
                "soakload: 醒因非 Timeout（哑 Event 永不置位——跨表 wake 面破损）");
    }
}

/// ai_pong（prio 32，bench 对 B 端）：fa_pong 同构、AI_ROUNDS 轮、不触
/// ipc_fast 三计数器断言（demo bench 与 fa 口径分离——fa 断言虽已先过，别混
/// 进 demo 轮次的计数）。
extern "C" fn task_ai_pong(arg: usize) -> ! {
    use crate::handle::SIGNAL_READABLE;
    use crate::syscall::{NR_CHANNEL_RECV, NR_CHANNEL_SEND, NR_CLOCK_READ, NR_OBJECT_WAIT_ONE};
    let hb = arg as u32;
    let mut buf = [0u8; 8];
    for _ in 0..AI_ROUNDS {
        let mut now: u64 = 0;
        // SAFETY: 本任务内核栈局部变量，活过调用。
        let pnow = core::ptr::addr_of_mut!(now) as u64;
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "ai_pong: clock_read");
        let mut observed = 0u64;
        // SAFETY: 同上。
        let pobs = core::ptr::addr_of_mut!(observed) as u64;
        // 10s 帽兜底（fa_pong 同款：断链则 -ETIMEDOUT 断言失败 = smoke FAIL）。
        assert_eq!(
            svc6(NR_OBJECT_WAIT_ONE as u64, hb as u64, SIGNAL_READABLE,
                 now + 10_000_000_000, pobs, 0, 0),
            0,
            "ai_pong: wait READABLE"
        );
        assert!(observed & SIGNAL_READABLE != 0, "ai_pong: observed 须含 READABLE");
        let (mut n, mut nh): (u64, u64) = (8, 0);
        assert_eq!(
            svc6(NR_CHANNEL_RECV as u64, hb as u64, buf.as_mut_ptr() as u64,
                 core::ptr::addr_of_mut!(n) as u64, 0,
                 core::ptr::addr_of_mut!(nh) as u64, 0),
            0,
            "ai_pong: recv"
        );
        assert!(buf[..3] == *b"AIP", "ai_pong: 载荷须 AIP");
        buf[..3].copy_from_slice(b"AIR");
        assert_eq!(
            svc6(NR_CHANNEL_SEND as u64, hb as u64, buf.as_ptr() as u64, 4, 0, 0, 0),
            0,
            "ai_pong: 回件"
        );
    }
    berry_sched::exit_current()
}

/// ai_ping（prio 16，bench 对 A 端）：fa_ping 同构 + 收尾写 AI_RT_LAST →
/// signal E_done（bench 表 handle）通知 demo。RT 计量同 fa（CNTVCT 差累计/
/// 轮均）——bind 前后两轮同法，差分即 F9① 断言对象（先写 RT 再 signal：单
/// 核串行，demo 醒来读到的必是本轮值）。
extern "C" fn task_ai_ping(arg: usize) -> ! {
    use crate::handle::SIGNAL_READABLE;
    use crate::syscall::{
        NR_CHANNEL_RECV, NR_CHANNEL_SEND, NR_CLOCK_READ, NR_OBJECT_SIGNAL, NR_OBJECT_WAIT_ONE,
    };
    let ha = arg as u32;
    let h_done = (arg >> 32) as u32;
    let mut buf = [0u8; 8];
    let mut rt_ticks: u64 = 0;
    // min 种子 u64::MAX：首轮必落入；测量语义见 AI_RT_MIN 注释（噪声底）。
    let mut rt_min: u64 = u64::MAX;
    let mut floors = [u64::MAX; AI_WINDOWS];
    for i in 0..AI_ROUNDS {
        // 两侧均采用相同的 4×16 轮。只在窗间让出 CPU，绝无在测 RT 内停表、
        // 补样或剔除慢样本；间隔总请求量 3×2ms。pong 保持原 10s 有界等待。
        if i != 0 && i % AI_WINDOW_SIZE == 0 {
            let mut at = 0u64;
            assert_eq!(svc4(NR_CLOCK_READ as u64, 0, &raw mut at as u64, 0), 0);
            assert_eq!(svc4(crate::syscall::NR_THREAD_SLEEP as u64, at.saturating_add(2_000_000), 0, 0), 0);
        }
        buf[..4].copy_from_slice(b"AIP0");
        let t0 = berry_hal_aarch64::timer::cntvct();
        assert_eq!(
            svc6(NR_CHANNEL_SEND as u64, ha as u64, buf.as_ptr() as u64, 4, 0, 0, 0),
            0,
            "ai_ping: send（pong 在睡等 READABLE）"
        );
        let mut observed = 0u64;
        // SAFETY: 本任务内核栈局部变量，活过调用。
        let pobs = core::ptr::addr_of_mut!(observed) as u64;
        // S-4 4-3：有界等待，deadline = **MONOTONIC 纳秒**（`sys_object_wait_one`
        // 契约；clock_read 锚 + 1s 帽 = 正常轮 10× 余量，fail loud 语义不变；
        // pong 侧 10s 帽不动）。
        // 沿革定谳（三轮 lldb 尸检，雷册 §A118 修订版）：4-2 引入有界等待时
        // 把 `t0 + 10_000_000`（CNTVCT 周期数）直接喂给了 ns 语义参数——
        // `ns_to_vct` 换算后 deadline 恒在远古（62.5MHz 下阈值 t0 ≥ 1e7/15
        // ≈ 0.67M 周期 ≈ boot 后 ~11ms 起，任意时刻都过点），「睡到点」自
        // 出生起退化为**瞬时超时 poll**：SMP 下
        // pong 回件与 ping 的 poll 竞速，回件未落队即 -ETIMEDOUT 假阴性
        //（概率性 per-boot——同核直切链赢则绿、跨核竞速输则红）。尸检签名 =
        // 回件 AIR 活躺 ha 队列 + pong 已完成本轮回睡 + ping ETIMEDOUT——
        // 睡眠从未发生。修复 = 单位归一（同 pong 的 clock_read 锚）。
        let mut now: u64 = 0;
        // SAFETY: 同上。
        let pnow = core::ptr::addr_of_mut!(now) as u64;
        assert_eq!(svc4(NR_CLOCK_READ as u64, 0, pnow, 0), 0, "ai_ping: clock_read");
        assert_eq!(
            svc6(NR_OBJECT_WAIT_ONE as u64, ha as u64, SIGNAL_READABLE,
                 now + 1_000_000_000, pobs, 0, 0),
            0,
            "ai_ping: wait READABLE（断链超时即 FAIL）"
        );
        let (mut n, mut nh): (u64, u64) = (8, 0);
        assert_eq!(
            svc6(NR_CHANNEL_RECV as u64, ha as u64, buf.as_mut_ptr() as u64,
                 core::ptr::addr_of_mut!(n) as u64, 0,
                 core::ptr::addr_of_mut!(nh) as u64, 0),
            0,
            "ai_ping: recv 回件"
        );
        assert!(buf[..3] == *b"AIR", "ai_ping: 载荷须 AIR");
        let d = berry_hal_aarch64::timer::cntvct() - t0;
        rt_ticks += d;
        let window = (i / AI_WINDOW_SIZE) as usize;
        floors[window] = floors[window].min(d);
        rt_min = rt_min.min(d);
    }
    for (slot, floor) in AI_FLOORS.iter().zip(floors) {
        slot.store(floor, core::sync::atomic::Ordering::Relaxed);
    }
    AI_RT_LAST.store(rt_ticks / AI_ROUNDS, core::sync::atomic::Ordering::Relaxed);
    AI_RT_MIN.store(rt_min, core::sync::atomic::Ordering::Release);
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, h_done as u64, 0, AI_EV_DONE_BIT),
        0,
        "ai_ping: signal E_done"
    );
    berry_sched::exit_current()
}

/// 切片 11 副核空闲退避的 aarch64 证据：bringup 之后、PAR gate 之前副核全部空闲（没有
/// 任务，par 未开也不会偷取）。等 1 s 让指数退避到顶（100+200+400 ms，n 封顶 3 → 每
/// 800 ms 一跳），再开 2 s 窗口数每颗 AP 的 tick：退避前每 100 ms 一跳（~20），退避后
/// 应 ≤3（判 ≤4 留裕量）。主核此时仍在 boot DAIF 屏蔽窗，用 cntvct 忙等。
fn idle_backoff_evidence() {
    use berry_hal_aarch64::{smp, timer, uart_put_dec, uart_puts};
    let n = smp::nr_cpus();
    if n < 2 {
        return;
    }
    let hz = timer::cntfrq();
    if hz < 1000 {
        return;
    }
    let wait = |ms: u64| {
        let t0 = timer::cntvct();
        while timer::cntvct().wrapping_sub(t0) < hz / 1000 * ms {}
    };
    let boot: [u64; 32] = core::array::from_fn(|i| timer::cpu_fires(i));
    wait(1000);
    let before: [u64; 32] = core::array::from_fn(|i| timer::cpu_fires(i));
    wait(2000);
    let mut max_delta = 0u64;
    for c in 1..n {
        let d = timer::cpu_fires(c).wrapping_sub(before[c]);
        if d > max_delta {
            max_delta = d;
        }
    }
    uart_puts(b"A64 IDLE-BACKOFF ncores=");
    uart_put_dec(n as u64);
    uart_puts(b" settle=");
    for c in 1..n {
        uart_put_dec(before[c].wrapping_sub(boot[c]));
        uart_puts(b",");
    }
    uart_puts(b" window_ms=2000 max_ap_ticks=");
    uart_put_dec(max_delta);
    // 切片 13：副核 TEO 空闲态选择——窗口末每颗 AP 最近选中的深度（par 未开、退避到顶
    // 800 ms 时预期 ≥1；QEMU 上深度态在物理上仍是 wfi，见文档）。
    uart_puts(b" cstate=");
    for c in 1..n {
        uart_put_dec(u64::from(berry_sched::cpu_last_cstate(c)));
        uart_puts(b",");
    }
    if max_delta <= 4 {
        uart_puts(b" ok\n");
    } else {
        uart_puts(b" FAIL (secondary cores still waking per slice)\n");
    }
}
