//! gui-inputd —— GUI-4 段① I3 guest 入口：virtio-input 用户态输入服务
//! （常驻，实施依据 = docs/GUI-4实施设计草案-v1.0.md §5.2）。
//!
//! vnet/vblk 同链（musl target + berry-libc shim；MMIO 窗口经
//! `SpawnSpec::mmio_vmo` 映到 [`VIRTIO_MMIO_VA`]，berry-exec 单源）。扫 32
//! 槽按设备类（did=18）**逐槽分类**（ADR #111——`n_tablet == 1` 硬门禁已解除）：
//! config `EV_BITS` 位图里 `ABS_X`+`ABS_Y` 在场 = 平板、`REL_X`+`REL_Y` 在场
//! = 相对鼠标、都不在 = 键盘；`gui_inputd::plan_inputs` 定认领计划（指针源
//! 取首台平板，没有平板取首台相对鼠标；键盘至多一台）→ modern v2 协商（仅
//! VERSION_1——virtio-input 设备特性位为零，规范 §5.8.3）→ 平板读 config
//! ABS_INFO 定 X/Y 校准域（**以设备自述为准**，勿硬编 32767——§4.2；相对
//! 鼠标走像素坐标泵，不读 ABS_INFO）→ eventq(q0)
//! always-posted 预投 64×8B 读缓冲（QEMU 逐描述符一事件——`get_input_event`
//! 恰 8B）→ DRIVER_OK → serve() 经 berry-guiproto input 域分发
//! （INPUT_SUBSCRIBE / INPUT_POLL 严格串行 RPC）。没有指针设备时键盘独走
//! （指针泵空转、只收割键盘）。
//!
//! **缺席/拒绝 = 优雅退出**（§5.2-5——与 vnet 的 trap 面分工：设备全缺席/
//! 传输层拒绝/校准域缺席 → 一行诊断 + park 不 trap；真链断（syscall 面/
//! 设备完成项契约面）→ trap 只死自己）。**真机接线 = 段②**（rootfs 产链/
//! mkcpio/spawn 装配不在本刀）。
//!
//! 调度铁律（§5.2-4）：serve 空闲 = `berry_object_wait_many` 阻塞形态 +
//! 心跳 tick 重臂（v1 无设备可等待内核对象——poll 模型、GIC 不使能
//! virtio SPI，「设备项条件化入列」退化为单元素数组 + tick 兜底重查
//! used 环；恒满足项铁律天然满足——数组里没有恒真项）；INPUT_POLL =
//! 阻塞服务（1ms 步进收割直到泵有货或 30s 帽 → ST_EAGAIN——服务帽 <
//! client 会话帽纪律）；recv 收口容量 4（协议随行 handle 定值 0 + 富余，
//! nh != 0 → ST_BAD 分流不 trap——P6 A-4）；服务端永不主动 send（应答
//! 均为请求受激）。用户态进程自有 handle 表——私有表铁律天然满足。
//!
//! **GUI-5（docs/GUI-5实施设计草案-v1.0.md §3 #10）**：serve 升格两路
//! poll-first——wmd 推送端在席（`wm_push_h()`≠0，EFI 链 wmd 起）时并监
//! wm 表快照通道：WM_TABLE_WAIT 串行 park-应答循环（快照静态缓存 +
//! 超龄三层失效 Q11）+ drain 后逐事件 `wm_hit_test` **内存旁注**（Q9
//! 单源驻 berry-guiproto；Q10 粘滞锁定；Q16——INPUT_POLL 恒为泵唯一
//! drain 者，旁注非第二消费、不进 wire）。==0（rootfs 相 wmd 未起）时
//! 两路面/旁注/步进睡改形全门控——单通道现行为逐字节保留（46 标记面
//! 零漂移的构造保证）。
//!
//! **wmd 停摆刀 I3（联动小修）**：在途 WAIT 悬挂（>15s 无应答）强制清
//! 位重发一次 WAIT(0)（每悬挂段单发帽）——修「wmd 死于 WAIT 在途 ⇒ 探
//! 测门永闭 ⇒ 重探测零发」实锤弱点；重臂侧同版本不重臂 = 自持回声环
//! 截断（wmd 侧位移应答链点燃防御）。详注 `wm_probe_if_degraded` /
//! `wm_on_reply`。

// host 兜底 main：host `cargo test` 连带构建 bin target 时 guest 面整体
// 缺席（berry-libc 按目标门控——见 Cargo.toml 注），空壳防符号插入劫
// （T-1 实录：berry-libc 的 libc 同名符号劫 libSystem write 自旋）。
#[cfg(target_env = "musl")]
fn main() {
    guest::run();
}

#[cfg(not(target_env = "musl"))]
fn main() {}

#[cfg(target_env = "musl")]
mod guest {
    use berry_exec::{VIRTIO_MMIO_SLOTS, VIRTIO_MMIO_STRIDE, VIRTIO_MMIO_VA};
    use berry_guiproto as gp;
    use berry_policy::read_tier_projection;
    use berry_libc::io::{gift2_h, wm_push_h};
    use berry_sys::{
        berry_boot_event, berry_channel_recv, berry_channel_send, berry_clock_read, berry_handle_close,
        berry_object_wait_many, berry_object_wait_one, berry_thread_sleep, berry_vmo_commit,
        berry_vmo_create, berry_vmo_get_phys, berry_vmo_read, berry_vmo_write, classify_send,
        Handle, BERRY_ERR_AGAIN, CLOCK_MONOTONIC, SIGNAL_READABLE, SIGNAL_WRITABLE, SendOutcome,
    };
    use berry_virtio as vio;
    // 开机双模式（契约 §6.1 第 23 行）：就绪点投 `SYS_INPUTD`——阶段号取 berry-telface
    // 的号镜像（内核车道 `berry_boot_event` 文档所指，与 berry-bootprogress::stage 同值互钉）。
    use berry_telface::STAGE_SYS_INPUTD;
    use gui_inputd::{
        classify_input_device, key_frame, parse_ps2_aux_packet, plan_inputs, raw_from_wire, AbsCal,
        InputDevClass, InputPlan, KeyPump, PointerPump, PumpConfig, PumpEvent, RawInputEvent,
        ScreenGeom,
    };

    // 链接种子（vprobe/vnet 同款）：无引用则 berry-libc 的 crt0 不进链接。
    #[used]
    static CRT0_SEED: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

    /// 队列深（2 的幂、整环落一页）。**64 = 设备侧真上限**：QEMU
    /// virtio-input 的 eventq 以 64 深建队（hw/input/virtio-input.c
    /// `virtio_input_device_realize`：`virtio_add_queue(vdev, 64, ...)`），
    /// QueueNumMax 恒报 64——超此 `setup_queue` 的 `QueueNumMax < QSIZE`
    /// 执法即 trap（总攻审计拟 16→128，128 的分环几何虽仍在单页内但越
    /// 设备真约束，核对上游源后落 64 = 合法最大档）。分环几何（对拍
    /// `vio::RingLayout::new` 同算术）：desc 64×16B=1024 + avail 头 4 +
    /// 环 2×64=128 + used_event 2 → 256 对齐垫至 used 基 1280 + used 头
    /// 4 + 环 8×64=512 + avail_event 2 = **1798B ≤ 4KiB 页 0**；缓冲带
    /// 64×8B=512B ≤ 页 1（DMA_LEN 8192 不动）。
    const QSIZE: u16 = 64;
    /// eventq 读缓冲数（= qsize）：每缓冲一描述符恰容一事件（QEMU
    /// virtio_input_send 逐描述符取一元素——8B 恰长是最优投递形态）。
    const EVT_BUF_SZ: usize = vio::input::INPUT_EVENT_SZ;
    /// DMA VMO 几何：页 0 event ring / 页 1 事件缓冲带（64×8B——结构分页
    /// vnet 惯例；缓冲带只用页首 512B，清晰优先于字节节省）。
    const DMA_LEN: u64 = 8192;
    const RING_PAGE: u64 = 0;
    const BUF_PAGE: u64 = 4096;
    /// STATUS 复位回读帽：1s（真机复位 ms 级；QEMU 同步即 0）。
    const RESET_CAP_NS: u64 = 1_000_000_000;
    /// INPUT_POLL 阻塞服务步进：1ms 绝对 deadline 睡（让出 CPU 不空转）。
    const POLL_STEP_NS: u64 = 1_000_000;
    /// INPUT_POLL 阻塞服务帽：30s（< client 侧会话帽 90s——「服务帽 <
    /// client 帽」纪律；到点 ST_EAGAIN 而非自陷）。
    const POLL_BLOCK_CAP_NS: u64 = 30_000_000_000;
    /// serve 空闲心跳 tick：20ms（超时 = 心跳非死线——回环顶重查 used 环
    /// 后重臂续等；P6 A-3 echo 同款语义，段② 按消费节奏可调）。tick 同时是
    /// **无消费窗口的设备层收割节奏**：eventq 预投 QSIZE=64 缓冲、QEMU
    /// virtio_input_send 缓冲到 SYN_REPORT 再逐描述符取用，耗尽即整批丢弃
    /// （virtqueue_pop 失败段全部 unpop 后 qindex 清零）——空闲期输入超过
    /// 64 事件/tick 时尾部被设备静默丢弃（press 送达而 release 丢弃可致泵
    /// 接触态滞留，至下次真实接触自愈）；64 缓冲 = 60Hz 指针流（每报 3-4
    /// wire 事件）约 16 报 ≈ 267ms 无收割容忍（原 16 缓冲 ≈ 4 报 ≈ 67ms，
    /// 4 倍），tick 自 100ms 收窄到 20ms 把无在途 poll 的收割缝再缩 5 倍
    /// ——覆盖 1080P 软渲染帧窗与点击引发的同步 RPC 链停顿（总攻 input
    /// 路 P1-①/② 扩容）。离散转移零丢的结构性根治 = v2 IRQ 面（§5.2-5 注）。
    const SVC_TICK_NS: u64 = 20_000_000;
    /// 应答 send EBUSY 重臂帽：10s（vnet 同档）。
    const SEND_REARM_NS: u64 = 10_000_000_000;
    /// 观测面 tally 周期：60s（真机场放久后服务环疑似停转——收割停/转发
    /// 停，零日志零痕迹；每拍一行固定前缀「gui-inputd: tally 」的旁路心跳：
    /// 行缺席 = 环停转（卡在 wait/send/park 面），行在场而计数冻结 = 环转
    /// 但收割/应答停——两级定位面。第 10 拍附 wm 面一行。行可迟到：纯
    /// poll 帽路径最坏 60+30+0.02 ≈ 90s；send_rep EBUSY 重臂每轮再 +10s
    /// （迟到上界 90+10k s，「send EBUSY 计」行在卷即自愈形）——巡检
    /// 哨按缺席 ≥2× 周期（≥120s）立案，勿以 ~90s 假阳性。
    const TALLY_PERIOD_NS: u64 = 60_000_000_000;
    /// 键队列丢新即时行的帽（累计数进 tally kd=，即时行只为当场可见）。
    const KEY_DROP_LOG_MAX: u32 = 8;
    /// GUI-5：wmd 推送快照超龄帽（Q11-②——age 超此值视同缺席，旁注降级
    /// 记账不命中；③降级态每帽值一跳重发 WAIT(0) 重探测）。
    const SNAPSHOT_STALE_CAP_NS: u64 = 10_000_000_000;
    /// 在途 WAIT 悬挂判据（wmd 停摆刀 I3）：发送起超此龄仍无应答 = 疑似
    /// 悬挂（wmd 死于 WAIT 在途 / 应答被丢）——强制清 outstanding 重发
    /// 一次 WAIT(0)，修「门永闭 ⇒ 重探测零发」。取 15s = 超龄帽 10s +
    /// 裕量：健康稳态（表安静、唯一 WAIT park 在 wmd 席上）在途超 10s
    /// 属正常，裕量把强制重发压到「快照已判降级之后」才可能触发。
    const WAIT_HUNG_CAP_NS: u64 = 15_000_000_000;
    /// 屏幕几何兜底：泵构造先于首张 wmd 快照时的 800×600 初值；快照
    /// 到达即经 `PointerPump::set_geom` 换真显示域（Q15）。快照缺席/畸形
    /// 的降级态保留初值，事件坐标按兜底域归一。
    const SCREEN_W: u32 = 800;
    const SCREEN_H: u32 = 600;

    const ZERO_SAMPLE: gp::Sample = gp::Sample { timestamp_ns: 0, x: 0, y: 0 };
    const ZERO_PE: PumpEvent = PumpEvent {
        phase: 0,
        device_id: 0,
        buttons: 0,
        flags: 0,
        pointer_id: 0,
        timestamp_ns: 0,
        x: 0,
        y: 0,
        pressure: 0,
        history_len: 0,
        history: [ZERO_SAMPLE; gp::INPUT_SAMPLES_MAX - 1],
    };
    const ZERO_WPE: gp::PointerEvent = gp::PointerEvent {
        phase: 0,
        device_id: 0,
        buttons: 0,
        flags: 0,
        pointer_id: 0,
        timestamp_ns: 0,
        x: 0,
        y: 0,
        pressure: 0,
        contact_major: 0,
        contact_minor: 0,
        history: [ZERO_SAMPLE; gp::INPUT_SAMPLES_MAX - 1],
        history_len: 0,
    };

    /// ring 暂存页（初始建制专用——单线程独占窗；refill 走字节粒度
    /// vmo_write 不经此页，vnet RXSTAGE 同款）。
    static mut RINGSTAGE: [u8; 4096] = [0; 4096];

    /// 已认领设备的寄存器基 ×2（trap 整洁面用——单线程进程、认领后恒定；
    /// null = 该槽未认领：find 面自陷时设备尚未到手，无队列可撤。槽 0 =
    /// 指针源〔平板 / 相对鼠标——没有指针设备时恒 null〕、槽 1 = 键盘——
    /// 键盘缺席/降级时保持 null）。
    static mut CLAIMED_REGS: [*mut u32; 2] = [core::ptr::null_mut(); 2];

    /// DMA 面（vnet Dma 同款纯 VMO 机制——从不进任何地址空间）。
    struct Dma {
        vmo: Handle,
        lay: vio::RingLayout,
        ring_pa: u64,
        buf_pa: u64,
        /// 已收割数（与设备 used.idx 对账的自由运行 u16）。
        harvested: u16,
        /// 已发布数（avail.idx 的驱动侧权威——refill 续挂对账用）。
        posted: u16,
    }

    /// 已认领设备的 DMA 面 + 寄存器基（指针源与键盘同形——serve/serve_poll 的
    /// harvest 经它；`None` = 该类设备缺席/降级，对应 harvest 整段门控）。
    struct Dev {
        d: Dma,
        regs: *mut u32,
    }

    /// 收割喂泵抽象：环收割协议（used 环对账/回填/完成项契约执法）对两台
    /// 设备同一份——只有「事件给谁消化」不同（PointerPump 手势状态机 /
    /// KeyPump 键翻译），泵类型经本 trait 参数化，harvest 单源不复制。
    trait EventPump {
        fn feed(&mut self, ev: gui_inputd::RawInputEvent);
    }

    impl EventPump for PointerPump {
        fn feed(&mut self, ev: gui_inputd::RawInputEvent) {
            PointerPump::feed(self, ev); // 内建方法单发（防 trait 递归）
        }
    }

    impl EventPump for KeyPump {
        fn feed(&mut self, ev: gui_inputd::RawInputEvent) {
            KeyPump::feed(self, ev);
        }
    }

    pub(super) fn run() {
        // Consume the tier projection before probing devices (including PS/2).
        let tier = match read_tier_projection(berry_libc::io::self_proc_h()) {
            Some(p) => p,
            None => {
                eprintln!("gui-inputd: tier receipt unavailable; park");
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
        if !tier.gui_enabled() {
            eprintln!("gui-inputd: no-screen tier; park");
            berry_libc::park();
        }
        #[cfg(target_arch = "x86_64")]
        if berry_libc::io::stdin_h() != 0 { ps2_serve(); }
        let plan = match find_input_devices() {
            Some(p) => p,
            None => berry_libc::park(), // 诊断行已在 find 内打——优雅退出
        };
        // —— 指针源（ADR #111：平板优先，其次相对鼠标；没有指针设备 = 键盘独走）。
        // 平板：协商 → ABS_INFO 校准域（以设备自述为准）→ 绝对泵。相对鼠标：协商
        // → 相对泵（像素坐标 = 夹在屏内的累积位移，不读 ABS_INFO）。两形共用
        // eventq 建制（setup_dma / setup_queue / post_events / DRIVER_OK + kick）。
        // 键盘独走：指针泵空转（永不出事件）、CLAIMED_REGS[0] 保持 null——下面的
        // 指针段整段跳过。指针源的协商序与 ADR #111 之前逐字相同（CLAIMED →
        // 复位/协商 → ABS_INFO → 建队 → DRIVER_OK），生产拓扑行为零漂移。
        let geom = ScreenGeom { w: SCREEN_W, h: SCREEN_H };
        let mut pointer: Option<Dev> = None;
        let mut cal: Option<(vio::input::InputAbsInfo, vio::input::InputAbsInfo)> = None;
        // 缺省泵 = 相对泵：相对鼠标与键盘独走两形都用它（键盘独走时永不被喂）。
        let mut pump = PointerPump::new_relative(geom, gp::DELIVERY_BATCHED);
        if let Some((slot, kind)) = plan.pointer {
            let regs = mmio(slot);
            // SAFETY: 单线程进程；认领后恒定（trap() 的整洁面读它）。
            unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(CLAIMED_REGS[0]), regs) };
            if !negotiate(regs) {
                println!("gui-inputd: 协商拒绝（无 VERSION_1/复位超时）；park");
                berry_libc::park();
            }
            if kind == InputDevClass::Tablet {
                let (ax, ay) = match (
                    read_absinfo(regs, vio::input::ABS_X),
                    read_absinfo(regs, vio::input::ABS_Y),
                ) {
                    (Some(a), Some(b)) => (a, b),
                    _ => {
                        println!("gui-inputd: ABS_INFO 缺席（归一化域不可得）；park");
                        berry_libc::park()
                    }
                };
                if ax.max <= ax.min || ay.max <= ay.min {
                    // 设备自述域退化：泵构造 assert 会 panic——缺席面提前优雅退出
                    println!("gui-inputd: ABS 域退化 x=[{},{}] y=[{},{}]；park", ax.min, ax.max, ay.min, ay.max);
                    berry_libc::park();
                }
                pump = PointerPump::new(PumpConfig {
                    geom,
                    cal: AbsCal { min_x: ax.min, max_x: ax.max, min_y: ay.min, max_y: ay.max },
                    delivery: gp::DELIVERY_BATCHED,
                });
                cal = Some((ax, ay));
            }
            let mut d = setup_dma();
            // eventq = q0（规范 §5.8.6；statusq q1 v1 不建）。DRIVER_OK 前先挂
            // 缓冲——设备从此有缓冲可写。
            setup_queue(regs, 0, d.ring_pa, &d.lay);
            post_events(&mut d);
            wr(
                regs,
                vio::mmio::STATUS,
                vio::ST_ACKNOWLEDGE | vio::ST_DRIVER | vio::ST_FEATURES_OK | vio::ST_DRIVER_OK,
            );
            // 初始填充后的 kick（规范整洁面；dmb 先行——整页写在门铃前排序）。
            // SAFETY: 纯屏障指令，无内存操作数。
            unsafe { core::arch::asm!("dmb ish") };
            wr(regs, vio::mmio::Q_NOTIFY, 0);
            pointer = Some(Dev { d, regs });
        }
        let kslot = plan.keyboard;
        // 键盘第二实例（认领计划里的键盘槽）：全序与指针源同形（二次
        // negotiate / 独立 8KiB VMO 的 setup_dma / setup_queue / post_events
        // / DRIVER_OK + kick）。**协商拒绝 = 降级无键盘面**（诊断行 + kb
        // 维持 None），不 park 整个输入服务——键盘是辅助设备，指针链不
        // 受牵连；CLAIMED_REGS[1] 只在 DRIVER_OK 写入前登基（此后设备才
        // 拥有环——trap 整洁面从这一刻起须能撤它）。
        let mut kb: Option<Dev> = None;
        if let Some(ks) = kslot {
            let regs2 = mmio(ks);
            if negotiate(regs2) {
                let mut d2 = setup_dma();
                setup_queue(regs2, 0, d2.ring_pa, &d2.lay);
                post_events(&mut d2);
                // SAFETY: 单线程进程；认领后恒定（trap() 的整洁面读它）。
                unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(CLAIMED_REGS[1]), regs2) };
                wr(
                    regs2,
                    vio::mmio::STATUS,
                    vio::ST_ACKNOWLEDGE | vio::ST_DRIVER | vio::ST_FEATURES_OK | vio::ST_DRIVER_OK,
                );
                // SAFETY: 纯屏障指令，无内存操作数。
                unsafe { core::arch::asm!("dmb ish") };
                wr(regs2, vio::mmio::Q_NOTIFY, 0);
                kb = Some(Dev { d: d2, regs: regs2 });
            } else {
                println!("gui-inputd: 键盘槽 {} 协商拒绝——降级无键盘面", ks);
            }
        }
        // up 行保留「gui-inputd: up」字样（tools/smoke.sh fail 文案引用）；行尾
        // 按拓扑扩注指针源（平板带校准域——ADR #111 之前的逐字原形 / 相对鼠标
        // rel / 无指针 none）与键盘认领态。
        let kb_ok = kslot.filter(|_| kb.is_some());
        if let (Some((ax, ay)), Some((slot, InputDevClass::Tablet))) = (cal, plan.pointer) {
            up_line(
                format_args!(
                    "gui-inputd: up slot={} q={}x{}B cal=x[{},{}] y[{},{}]",
                    slot,
                    QSIZE,
                    EVT_BUF_SZ,
                    ax.min,
                    ax.max,
                    ay.min,
                    ay.max
                ),
                kb_ok,
            );
        } else if let Some((slot, _)) = plan.pointer {
            up_line(format_args!("gui-inputd: up slot={} q={}x{}B rel", slot, QSIZE, EVT_BUF_SZ), kb_ok);
        } else {
            up_line(format_args!("gui-inputd: up slot=none"), kb_ok);
        }
        // 开机事件环（契约 §6.1 第 23 行「SYS_INPUTD | gui-inputd | 就绪」）：与
        // `gui-inputd: up` 同一时刻投一条——本进程由 svcmgr 经 SpawnSpec.boot_role
        // 授予角色；返回非零一律忽略（无角色 -EACCES / 老内核无 0x43 号），零新增串口行。
        let _ = berry_boot_event(0, STAGE_SYS_INPUTD, 0);
        // Only a negotiated absolute pointer with calibrated axes proves
        // touch on this reference board. Keyboard/mouse alone cannot do so.
        if std::env::args().nth(1).as_deref() == Some("--boot-ack") {
            let h = berry_libc::io::stdin_h();
            // Private boot ACK: calibrated absolute input, keyboard, relative
            // pointer. Never count the same virtio-tablet as an external mouse.
            let ready = u8::from(cal.is_some() && pointer.is_some())
                | (u8::from(kb_ok.is_some()) << 1)
                | (u8::from(cal.is_none() && pointer.is_some()) << 2);
            let _ = berry_channel_send(h, &ready, 1, core::ptr::null(), 0);
            let _ = berry_handle_close(h);
        }
        let mut kpump = KeyPump::new();
        serve(pointer.as_mut(), kb.as_mut(), &mut pump, &mut kpump);
    }

    /// up 行（对外自述）：`head` 是已格式化的行头，行尾补键盘认领态。
    fn up_line(head: core::fmt::Arguments, kb: Option<usize>) {
        match kb {
            Some(ks) => println!("{head} kb=slot {ks}"),
            None => println!("{head} kb=none"),
        }
    }

    /// 扫 32 槽按设备类**逐槽分类、定认领计划**（vnet find_device 对称面；did=18
    /// 按类分流——net/block 槽合法同席不算）。分类探测 = config `EV_BITS` 位图
    /// （`has_abs_xy` / `has_rel_xy`）：绝对轴在场 = 平板、相对轴在场 = 相对鼠标、
    /// 都不在 = 键盘（`classify_input_device` 单源）；认领计划归 `plan_inputs`
    /// ADR #111：首台平板优先，其次相对鼠标；键盘至多 1。legacy 和未选槽不认领，
    /// 三类全缺席才诊断 + park；已授窗口坏 magic → trap（§5.2-5）。
    fn find_input_devices() -> Option<InputPlan> {
        // q35: never probe the unmapped ARM window or claim console input.
        if cfg!(target_arch = "x86_64") {
            eprintln!("gui-inputd: no PS/2 grant; park");
            return None;
        }
        // SAFETY: 窗口经 spawn 映射（Device-nGnRnE）；逐字 volatile；只读
        // ID 头（写面在协商序内；分类探测的 config 写在 did=18 命中的槽上）。
        let base = VIRTIO_MMIO_VA as *const u32;
        let mut hits = [0usize; VIRTIO_MMIO_SLOTS];
        let mut n = 0usize;
        for slot in 0..VIRTIO_MMIO_SLOTS {
            let regs = unsafe { base.add(slot * (VIRTIO_MMIO_STRIDE / 4)) };
            if unsafe { core::ptr::read_volatile(regs) } != vio::mmio::MAGIC_VAL {
                println!("gui-inputd: slot {} bad magic", slot);
                trap();
            }
            let did = unsafe { core::ptr::read_volatile(regs.add(vio::mmio::DEVICE_ID / 4)) };
            if did == vio::mmio::DEVICE_ID_INPUT {
                hits[n] = slot;
                n += 1;
            }
        }
        // 逐槽分类 + 版本检查：legacy 槽不进认领计划（哪一类坏了只少那一类——
        // 旧「键盘是增强面，legacy 降级不连坐指针」的口径推广到三类）。
        let mut devs = [(0usize, InputDevClass::Keyboard); VIRTIO_MMIO_SLOTS];
        let mut m = 0usize;
        for i in 0..n {
            let slot = hits[i];
            let regs = mmio(slot);
            let class = classify_input_device(has_abs_xy(regs), has_rel_xy(regs));
            let ver = unsafe { core::ptr::read_volatile(regs.add(vio::mmio::VERSION / 4)) };
            if ver != vio::mmio::VERSION_MODERN {
                println!("gui-inputd: slot {} {} ver={}（legacy 不支）——不认领", slot, class_word(class), ver);
                continue;
            }
            devs[m] = (slot, class);
            m += 1;
        }
        let plan = plan_inputs(devs[..m].iter().copied());
        for &(slot, class) in &devs[..m] {
            let claimed = match class {
                InputDevClass::Tablet => plan.pointer == Some((slot, InputDevClass::Tablet)),
                InputDevClass::Mouse => plan.pointer == Some((slot, InputDevClass::Mouse)),
                InputDevClass::Keyboard => plan.keyboard == Some(slot),
            };
            if !claimed {
                println!(
                    "gui-inputd: slot {} {}不认领（指针源 slot {}、键盘 slot {}已定）",
                    slot,
                    class_word(class),
                    plan.pointer.map_or(-1isize, |(s, _)| s as isize),
                    plan.keyboard.map_or(-1isize, |s| s as isize)
                );
            }
        }
        if !plan.accepts() {
            println!("gui-inputd: input slots = {}（无指针无键盘）；park", n);
            return None;
        }
        Some(plan)
    }

    /// 诊断行里的类名（带空格尾——拼进句子里）。
    fn class_word(class: InputDevClass) -> &'static str {
        match class {
            InputDevClass::Tablet => "平板类",
            InputDevClass::Mouse => "相对鼠标类",
            InputDevClass::Keyboard => "键盘类",
        }
    }
    /// 占用槽的寄存器基（u32 字指针——偏移一律 `/4` 进字单位）。
    fn mmio(slot: usize) -> *mut u32 {
        (VIRTIO_MMIO_VA + (slot * VIRTIO_MMIO_STRIDE) as u64) as *mut u32
    }

    fn rd(regs: *mut u32, off: usize) -> u32 {
        // SAFETY: 窗口已映射；对齐 u32 volatile 读。
        unsafe { core::ptr::read_volatile((regs as *const u32).add(off / 4)) }
    }

    fn wr(regs: *mut u32, off: usize, v: u32) {
        // SAFETY: 同上；volatile 写（Device-nGnRnE，写不合并）。
        unsafe { core::ptr::write_volatile(regs.add(off / 4), v) }
    }

    /// 单调钟现值（失败 = clock 面断链，loud）。
    fn now() -> u64 {
        let mut t = 0u64;
        if berry_clock_read(CLOCK_MONOTONIC, &mut t) != 0 {
            trap();
        }
        t
    }

    /// 自陷：读未映射地址 → D-abort(lower) → `user_fault_exit` 只死自己
    /// （vprobe/vnet 同款——链断 loud）。
    ///
    /// **整洁面先行**（A-7 host-writer 同类残面）：已认领设备（两槽各查
    /// ——tablet + 键盘，null 槽跳过）则 STATUS=0 复位撤 avail 队列再自陷
    /// ——trap 只死自己，但 DRIVER_OK 下 avail 环仍指向 DMA VMO 帧时，
    /// 后续宿主输入事件会让设备继续向这些帧 DMA 8B；进程死后 VMO 归还
    /// buddy = 设备写已回收帧、静默腐化无关进程（vnet 退出复位同款）。
    /// 回读帽 = 定次自旋（QEMU 同步即 0；clock/sleep 可能正是 trap 成因，
    /// 不依赖两者）；复位失败不拦死路。
    #[cold]
    fn trap() -> ! {
        // SAFETY: 单线程进程；CLAIMED_REGS 认领后恒定（两槽各自判 null）。
        let claimed = unsafe { core::ptr::read_volatile(core::ptr::addr_of!(CLAIMED_REGS)) };
        for regs in claimed {
            if !regs.is_null() {
                wr(regs, vio::mmio::STATUS, 0);
                for _ in 0..1_000_000 {
                    if rd(regs, vio::mmio::STATUS) == 0 {
                        break;
                    }
                    core::hint::spin_loop();
                }
            }
        }
        // SAFETY: 故意触发的未映射读（0x4000_0000 与用户布局无交集——家族
        // 惯例值）。
        unsafe { core::ptr::read_volatile(0x4000_0000usize as *const u64) };
        loop {
            core::hint::spin_loop();
        }
    }

    /// modern 协商（vnet 同形裁剪）：复位（1s 帽）→ ACK|DRIVER → 特性页读
    /// （页 1 须供 VERSION_1）→ 驱动侧全零收 + VERSION_1（virtio-input 设备
    /// 特性位为零，规范 §5.8.3）→ FEATURES_OK 回读验。**false = 优雅退出**
    /// （传输层拒绝/复位超时——设备病 ≠ 链断，§5.2-2）。
    fn negotiate(regs: *mut u32) -> bool {
        wr(regs, vio::mmio::STATUS, 0);
        let deadline = now() + RESET_CAP_NS;
        loop {
            if rd(regs, vio::mmio::STATUS) == 0 {
                break;
            }
            let t = now();
            if t >= deadline {
                println!("gui-inputd: STATUS 复位回读超时");
                return false;
            }
            if berry_thread_sleep(t + POLL_STEP_NS) != 0 {
                trap();
            }
        }
        wr(regs, vio::mmio::STATUS, vio::ST_ACKNOWLEDGE | vio::ST_DRIVER);
        wr(regs, vio::mmio::DEV_FEAT_SEL, 1);
        let f1 = rd(regs, vio::mmio::DEV_FEAT);
        if f1 & vio::FEAT_VERSION_1 == 0 {
            println!("gui-inputd: 无 VERSION_1（f1={:#x}）", f1);
            return false; // modern 传输层必供（规范 MUST）——legacy 优雅退出
        }
        wr(regs, vio::mmio::DRV_FEAT_SEL, 0);
        wr(regs, vio::mmio::DRV_FEAT, 0);
        wr(regs, vio::mmio::DRV_FEAT_SEL, 1);
        wr(regs, vio::mmio::DRV_FEAT, vio::FEAT_VERSION_1);
        wr(
            regs,
            vio::mmio::STATUS,
            vio::ST_ACKNOWLEDGE | vio::ST_DRIVER | vio::ST_FEATURES_OK,
        );
        if rd(regs, vio::mmio::STATUS)
            != vio::ST_ACKNOWLEDGE | vio::ST_DRIVER | vio::ST_FEATURES_OK
        {
            println!("gui-inputd: FEATURES_OK 回读异常");
            return false; // 设备撤 FEATURES_OK/置 FAILED = 协商拒绝
        }
        true
    }

    // ---- config 查询区（136B @0x100 字节口径——select/subsel 是单字节
    // 寄存器，整字写会砸邻位；规范 §5.8.4）----

    fn cfg_rd8(regs: *mut u32, off: usize) -> u8 {
        // SAFETY: 窗口已映射；单字节 volatile 读。
        unsafe { core::ptr::read_volatile((regs as *const u8).add(off)) }
    }

    fn cfg_wr8(regs: *mut u32, off: usize, v: u8) {
        // SAFETY: 同上；单字节 volatile 写。
        unsafe { core::ptr::write_volatile((regs as *mut u8).add(off), v) }
    }

    /// ABS_INFO 查询（subsel = ABS 轴号）：select/subsel 写 → size 回读 →
    /// union 前 20B 逐字节读 → `parse_input_absinfo` 恰长解析（size 撒谎/
    /// 轴缺席 → None——归一化域不可得走优雅退出）。
    fn read_absinfo(regs: *mut u32, axis: u16) -> Option<vio::input::InputAbsInfo> {
        cfg_wr8(regs, vio::mmio::CONFIG, vio::input::INPUT_CFG_SEL_ABS_INFO);
        cfg_wr8(regs, vio::mmio::CONFIG + 1, axis as u8);
        let size = cfg_rd8(regs, vio::mmio::CONFIG + 2) as usize;
        if size != 20 {
            return None; // 恰长执法（§4.3——size 域撒谎早拒）
        }
        let mut buf = [0u8; 20];
        for i in 0..20 {
            buf[i] = cfg_rd8(regs, vio::mmio::CONFIG + 8 + i);
        }
        vio::input::parse_input_absinfo(&buf)
    }

    /// 分类探测（认领门逐槽分类）：config `EV_BITS(ev_type)` 位图里 `a`+`b` 双位
    /// 都在场。平板判据 = `EV_ABS` 的 `ABS_X`+`ABS_Y`（virtio-tablet）；相对鼠标
    /// 判据 = `EV_REL` 的 `REL_X`+`REL_Y`（virtio-mouse——平板的 `EV_REL` 位图
    /// 里只有滚轮位，不会被误判）；两个判据都不中 = 键盘（QEMU virtio-keyboard
    /// 两类轴位图 size 都是 0）。位判走 `bitmap_test` 单源（LSB-first，越图幅恒
    /// false——「缺席」与「位图短」同判，分类面天然免疫 size 野值）；size 越出
    /// union 128B 窗 = 设备面野值，钳到窗幅（窗口外字节不读）。
    fn has_bits(regs: *mut u32, ev_type: u16, a: u16, b: u16) -> bool {
        cfg_wr8(regs, vio::mmio::CONFIG, vio::input::INPUT_CFG_SEL_EV_BITS);
        cfg_wr8(regs, vio::mmio::CONFIG + 1, ev_type as u8);
        let size = cfg_rd8(regs, vio::mmio::CONFIG + 2) as usize;
        if size == 0 {
            return false;
        }
        let n = if size > 128 { 128 } else { size };
        let mut bm = [0u8; 128];
        for i in 0..n {
            bm[i] = cfg_rd8(regs, vio::mmio::CONFIG + 8 + i);
        }
        vio::input::bitmap_test(&bm[..n], a) && vio::input::bitmap_test(&bm[..n], b)
    }

    /// 平板判据：`EV_ABS` 位图里 `ABS_X`+`ABS_Y` 双位在场。
    fn has_abs_xy(regs: *mut u32) -> bool {
        has_bits(regs, vio::input::EV_ABS, vio::input::ABS_X, vio::input::ABS_Y)
    }

    /// 相对鼠标判据：`EV_REL` 位图里 `REL_X`+`REL_Y` 双位在场。
    fn has_rel_xy(regs: *mut u32) -> bool {
        has_bits(regs, vio::input::EV_REL, gui_inputd::REL_X, gui_inputd::REL_Y)
    }
    /// DMA VMO + 几何（vnet setup_dma 同款）：页 0 ring PA / 页 1 缓冲带 PA。
    fn setup_dma() -> Dma {
        let lay = match vio::RingLayout::new(QSIZE as usize) {
            Some(l) => l,
            None => trap(), // qsize=64 恒在单页承诺内（几何验算见 QSIZE 注）；防御面
        };
        let mut vmo = 0 as Handle;
        if berry_vmo_create(DMA_LEN, 0, &mut vmo) != 0 || vmo == 0 {
            println!("gui-inputd: vmo_create 失败");
            trap();
        }
        if berry_vmo_commit(vmo, 0, DMA_LEN) != 0 {
            println!("gui-inputd: commit 失败");
            trap();
        }
        let mut ring_pa = 0u64;
        let mut buf_pa = 0u64;
        if berry_vmo_get_phys(vmo, RING_PAGE, &mut ring_pa) != 0
            || berry_vmo_get_phys(vmo, BUF_PAGE, &mut buf_pa) != 0
        {
            println!("gui-inputd: get_phys 失败");
            trap();
        }
        Dma { vmo, lay, ring_pa, buf_pa, harvested: 0, posted: 0 }
    }

    /// 建队列 q0（vnet setup_queue 同形）：Q_SEL → QueueNumMax 检 → Q_NUM →
    /// Q_READY=0 → 三址 LOW+HIGH → Q_READY=1 回读（modern 序）。
    fn setup_queue(regs: *mut u32, qsel: u32, ring_pa: u64, lay: &vio::RingLayout) {
        wr(regs, vio::mmio::Q_SEL, qsel);
        let qmax = rd(regs, vio::mmio::Q_NUM_MAX);
        if qmax < QSIZE as u32 {
            println!("gui-inputd: q{} QueueNumMax={} < {}", qsel, qmax, QSIZE);
            trap();
        }
        wr(regs, vio::mmio::Q_NUM, QSIZE as u32);
        wr(regs, vio::mmio::Q_READY, 0);
        wr(regs, vio::mmio::Q_DESC_LOW, ring_pa as u32);
        wr(regs, vio::mmio::Q_DESC_HIGH, (ring_pa >> 32) as u32);
        wr(regs, vio::mmio::Q_AVAIL_LOW, (ring_pa + lay.avail_off as u64) as u32);
        wr(regs, vio::mmio::Q_AVAIL_HIGH, ((ring_pa + lay.avail_off as u64) >> 32) as u32);
        wr(regs, vio::mmio::Q_USED_LOW, (ring_pa + lay.used_off as u64) as u32);
        wr(regs, vio::mmio::Q_USED_HIGH, ((ring_pa + lay.used_off as u64) >> 32) as u32);
        wr(regs, vio::mmio::Q_READY, 1);
        if rd(regs, vio::mmio::Q_READY) != 1 {
            println!("gui-inputd: q{} Q_READY 回读 != 1", qsel);
            trap();
        }
    }

    /// 挂 64 个事件读缓冲（页 1 逐 8B 一格，DESC_F_WRITE——设备写；QEMU
    /// virtio_input_send 逐描述符取一元素，8B 恰长 = 最优投递）：RINGSTAGE
    /// 零基组 desc 表 + avail 环 → 整页落盘（vnet post_rx 同形）。put_desc
    /// 与 publish 的 None 一律 loud（vblk 同款执法——此前 put_desc 的 `let _`
    /// 静默吞 None = 描述符未落环仍 publish，设备读到陈旧 desc 行；几何恒在
    /// 页内，防御面）。
    fn post_events(d: &mut Dma) {
        // SAFETY: 单线程独占窗；RINGSTAGE 首次使用即零基。
        let ring: &mut [u8; 4096] = unsafe { &mut *core::ptr::addr_of_mut!(RINGSTAGE) };
        // avail.idx 复位起点：RINGSTAGE 是两台设备共用的建制暂存页——首台
        // 建制后 idx 残留 64，第二台若续跑（64→128），其首次 refill 会把
        // idx 写回 65 = 自由运行计数倒退（设备面违约）。每次建制独立从 0
        // 起点记账（desc 表与 avail.ring 槽位随后全量重写，无需另复位）。
        ring[d.lay.avail_off + 2] = 0;
        ring[d.lay.avail_off + 3] = 0;
        for i in 0..QSIZE as usize {
            let addr = d.buf_pa + (i * EVT_BUF_SZ) as u64;
            if vio::put_desc(
                ring,
                &d.lay,
                i,
                addr,
                EVT_BUF_SZ as u32,
                vio::DESC_F_WRITE,
                0,
            )
            .is_none()
            {
                println!("gui-inputd: put_desc q0 desc {} 失败（idx>=qsize 或环页越界）", i);
                trap(); // 几何恒在页内，防御面
            }
        }
        for i in 0..QSIZE as usize {
            if vio::publish(ring, &d.lay, i as u16).is_none() {
                println!("gui-inputd: publish q0 head {} 失败（qsize=0 或环页越界）", i);
                trap(); // 布局几何恒在页内，防御面
            }
        }
        if berry_vmo_write(d.vmo, ring.as_ptr(), RING_PAGE, 4096) != 0 {
            trap();
        }
        d.posted = QSIZE;
    }

    /// 收割后回填事件缓冲（**同 id 重发布**，vnet refill_rx 同形——desc 表
    /// addr/len/WRITE 恒有效不重写）：只动 avail 区两处 2B——槽先落、idx
    /// 后进（次序 = 正确性：设备按 idx 变化消费新项）→ `dmb ish` → 门铃
    /// q0。字节粒度写避开整页回写砸设备拥有的 used 环（读写窗竞速丢完成）。
    fn refill_event(d: &mut Dma, regs: *mut u32, id: u16) {
        let slot = (d.posted % d.lay.qsize as u16) as usize;
        let b = [id as u8, (id >> 8) as u8];
        let off = RING_PAGE + d.lay.avail_off as u64 + 4 + (slot as u64) * 2;
        if berry_vmo_write(d.vmo, b.as_ptr(), off, 2) != 0 {
            trap();
        }
        d.posted = d.posted.wrapping_add(1);
        let b = [d.posted as u8, (d.posted >> 8) as u8];
        let off = RING_PAGE + d.lay.avail_off as u64 + 2;
        if berry_vmo_write(d.vmo, b.as_ptr(), off, 2) != 0 {
            trap();
        }
        // SAFETY: 纯屏障指令，无内存操作数（发布屏障——avail 两写在门铃
        // 前排序）。
        unsafe { core::arch::asm!("dmb ish") };
        wr(regs, vio::mmio::Q_NOTIFY, 0);
    }

    /// 收割已完成事件：poll used.idx（2B 短读——`used_idx` 的 vmo_read 直
    /// 达形态，vnet 同款「诊断与被测同源」纪律）→ 逐完成项读 8B 缓冲 →
    /// **ts_ns = dequeue 时刻打点**（规范无设备时间戳——Linux evdev 同款）
    /// → `raw_from_wire` → 泵 feed → 同 id 回填。无完成即返（非阻塞）。
    /// 泵类型参数化（`EventPump`——tablet 喂 PointerPump / 键盘喂
    /// KeyPump），环收割协议单源不复制。
    fn harvest<P: EventPump>(d: &mut Dma, regs: *mut u32, pump: &mut P) {
        loop {
            let mut u2 = [0u8; 2];
            if berry_vmo_read(d.vmo, u2.as_mut_ptr(), RING_PAGE + d.lay.used_off as u64 + 2, 2)
                != 0
            {
                trap();
            }
            let idx = u16::from_le_bytes([u2[0], u2[1]]);
            if idx == d.harvested {
                return;
            }
            let i = (d.harvested % QSIZE) as usize;
            let mut u8b = [0u8; 8];
            if berry_vmo_read(
                d.vmo,
                u8b.as_mut_ptr(),
                RING_PAGE + d.lay.used_off as u64 + 4 + (i as u64) * 8,
                8,
            ) != 0
            {
                trap();
            }
            let id = vio::get_u32(&u8b, 0).unwrap_or(u32::MAX);
            let len = vio::get_u32(&u8b, 4).unwrap_or(u32::MAX);
            if id >= QSIZE as u32 || len != EVT_BUF_SZ as u32 {
                // 设备完成项契约面断裂（id 越幅/长度非 8）——loud
                println!("gui-inputd: 坏完成项 id={} len={}", id, len);
                trap();
            }
            let mut eb = [0u8; 8];
            if berry_vmo_read(d.vmo, eb.as_mut_ptr(), BUF_PAGE + id as u64 * EVT_BUF_SZ as u64, 8)
                != 0
            {
                trap();
            }
            let wire_ev = match vio::input::get_input_event(&eb, 0) {
                Some(e) => e,
                None => trap(), // 8B 恒可解；防御面
            };
            let ts = now();
            pump.feed(raw_from_wire(ts, wire_ev));
            d.harvested = d.harvested.wrapping_add(1);
            refill_event(d, regs, id as u16);
        }
    }

    /// 观测面：send_rep EBUSY 重试累计（serve 60s tally 的 e 字段读点）。
    /// 静态从众 WM_CACHE 先例（单线程进程独占）——累计点在 send_rep 叶子，
    /// 调用链穿过 serve/serve_poll/wm_send_wait 多址，计数沿调用链逐层传
    /// 递需改四张函数签名，面过宽不值当。
    static mut SEND_EBUSY: u64 = 0;

    /// 应答发送（受激面——服务端永不主动 send）：EBUSY → wait WRITABLE
    /// 10s 重臂重发（阻塞形态，自旋形态的公平分槽面——G-eco-b 铁律）；
    /// 对端 DEAD 丢掉这条应答即返（订阅者先死不杀服务，分类单源
    /// `classify_send`）；其它错 = 链断 loud。观测面：EBUSY 重试计数——首轮
    /// 与每次翻倍各打一行（c=1/2/4/8…幂次节流防刷屏），累计入 [`SEND_EBUSY`]
    /// （控制流零改动——纯旁路）。
    fn send_rep(h: Handle, rep: &[u8]) {
        let mut c = 0u64; // 本轮 EBUSY 计（幂次节流打印的判据）
        loop {
            let s = berry_channel_send(h, rep.as_ptr(), rep.len(), core::ptr::null(), 0);
            match classify_send(s) {
                SendOutcome::Queued => return,
                // 对端 DEAD：订阅者已走，事件应答无处可投——丢弃即返，不
                // 打印不自陷（自陷 = 输入服务被单个死订阅者杀死）。
                SendOutcome::PeerGone => return,
                SendOutcome::Fatal(_) => {
                    println!("gui-inputd: send 失败 {}", s);
                    trap();
                }
                SendOutcome::Busy => {}
            }
            c += 1;
            // SAFETY: 单线程进程独占（WM_CACHE 同款面；serve tally 读点同
            // 进程串行）。
            unsafe { *core::ptr::addr_of_mut!(SEND_EBUSY) += 1 };
            if c.is_power_of_two() {
                println!("gui-inputd: send EBUSY 计 c={}", c);
            }
            let mut obs = 0u64;
            let _ = berry_object_wait_one(h, SIGNAL_WRITABLE, now() + SEND_REARM_NS, &mut obs);
            // 到点未通走下一轮 send 重验（obs 不作判据——重验循环兜底）
        }
    }

    /// 泵事件 → 协议事件（字段镜像——编码单源在 berry-guiproto）。
    fn to_wire(e: &PumpEvent) -> gp::PointerEvent {
        let mut hist = [ZERO_SAMPLE; gp::INPUT_SAMPLES_MAX - 1];
        hist[..e.history_len].copy_from_slice(&e.history[..e.history_len]);
        gp::PointerEvent {
            phase: e.phase,
            device_id: e.device_id,
            buttons: e.buttons,
            flags: e.flags,
            pointer_id: e.pointer_id,
            timestamp_ns: e.timestamp_ns,
            x: e.x,
            y: e.y,
            pressure: e.pressure,
            contact_major: 0,
            contact_minor: 0,
            history: hist,
            history_len: e.history_len,
        }
    }

    // ---- GUI-5：wmd 推送消费 + 命中旁注（§3 #10 / §7 Q9-Q11/Q16）----

    /// 命中旁注结果（**内存面记账，v1 不进 wire**——Q9 注解形）。
    enum WmTarget {
        /// 命中在册窗（命中/锁定 id）。
        Win(u16),
        /// 快照缺席/超龄——记账不命中（Q11-② 的 WM_TARGET_STALE 哨兵：
        /// 视同缺席，不主张派发目标）。
        Stale,
        /// 锁定窗不在最新快照——丢弃至解锁不重新命中（Q10 防手势跳窗
        /// clickjacking）。
        Gone,
        /// 无锁定未命中（DOWN 落点无窗 / 无 DOWN 面事件）。
        Miss,
    }

    /// wmd 快照缓存 + 旁注粘滞锁 + 记账（静态存储——version 在快照头内、
    /// age 用到达时刻打点；单线程进程 serve/serve_poll 两址独占）。
    struct WmCache {
        /// 最新快照（None = 从未到达）。
        snap: Option<gp::WmSnapshot>,
        /// 快照到达时刻（Q11-② 超龄判据）。
        born_ns: u64,
        /// 降级态上次重探测时刻（Q11-③——每帽值一跳）。
        probe_ns: u64,
        /// WAIT 在途位（guiproto 头注「每域严格串行 RPC、队列深 1」的
        /// 发送侧执法）：send 置位、应答到达清位；探测重发（Q11-③）在位
        /// 期间禁发——防「park 中 WAIT + 探测 WAIT(0)」双在途触发 wmd
        /// parked 单车位位移应答（R2 备注⑦ 现答现快照）联锁的自持回声
        /// 环（在途悬挂超 [`WAIT_HUNG_CAP_NS`] 的强制重发例外见
        /// `wm_probe_if_degraded`；重臂侧配对截断见 `wm_on_reply`）。
        outstanding: bool,
        /// 当前在途 WAIT 的发送时刻（I3 悬挂判据——`outstanding` 的龄；
        /// `wm_send_wait` 打点）。
        wait_ns: u64,
        /// 悬挂强制重发单发帽（I3）：本悬挂段（上次应答以来）已强制过 =
        /// true；任一应答到达（悬挂段终）回充 false——在途悬挂期间至多
        /// 强发一次，不对死通道连发。
        forced_sent: bool,
        /// 首快照诊断行已打（防逐快照刷屏——推送相 smoke 覆盖 = 零，行只
        /// 在手跑/联调面可见）。
        logged: bool,
        /// 降级迁沿记账（fresh→degraded 一行 tally 的防重打位）。
        degraded: bool,
        /// 粘滞锁 (pointer_id, 目标窗 id)（Q10——多指各自独立锁定；v1 泵
        /// 单接触位手势永不重叠，单车位结构性充分，GUI-8 多指泵扩表）。
        lock: Option<(u16, u16)>,
        // 旁注记账（诊断面——降级迁沿行打印）。
        n_hit: u64,
        /// 最近命中窗 id（tally 行回显——0 = 无）。
        hit_last: u16,
        n_stale: u64,
        n_gone: u64,
        n_miss: u64,
    }

    static mut WM_CACHE: WmCache = WmCache {
        snap: None,
        born_ns: 0,
        probe_ns: 0,
        outstanding: false,
        wait_ns: 0,
        forced_sent: false,
        logged: false,
        degraded: false,
        lock: None,
        n_hit: 0,
        hit_last: 0,
        n_stale: 0,
        n_gone: 0,
        n_miss: 0,
    };

    /// 快照鲜度裁决（Q11-②）：`Some` = 鲜（携引用）；`None` = 缺席/超龄
    /// （超龄视同缺席——记账不命中）。
    fn snap_fresh(c: &WmCache) -> Option<&gp::WmSnapshot> {
        let s = c.snap.as_ref()?;
        if now().saturating_sub(c.born_ns) > SNAPSHOT_STALE_CAP_NS {
            return None;
        }
        Some(s)
    }

    /// 锁定窗旁注（MOVE/收尾相位共面）：无锁定 Miss；锁定在 + 超龄 Stale；
    /// 锁定在 + 鲜 → 窗在册 Win / 窗失踪 Gone（丢弃至解锁）。
    fn lock_target(c: &mut WmCache) -> WmTarget {
        let Some((_, id)) = c.lock else {
            return WmTarget::Miss;
        };
        let Some(s) = snap_fresh(c) else {
            return WmTarget::Stale;
        };
        if s.entries[..s.count].iter().any(|w| w.id == id) {
            WmTarget::Win(id)
        } else {
            WmTarget::Gone
        }
    }

    /// 逐事件命中旁注（drain 后 to_wire 前调用——**不改 wire 事件**；Q16：
    /// INPUT_POLL 恒为泵唯一 drain 者，旁注非第二消费）。粘滞语义（Q10）：
    /// DOWN → `wm_hit_test`（Q9 单源）锁 pointer_id 目标窗；MOVE → 全投
    /// 锁定窗（跟手）；UP/CANCEL（含合成取消）→ 解锁；DOWN 无命中不锁。
    fn wm_annotate(e: &PumpEvent) {
        // SAFETY: 单线程进程（serve_poll 调用链内独占——RINGSTAGE 同款面）。
        let c = unsafe { &mut *core::ptr::addr_of_mut!(WM_CACHE) };
        let target = match e.phase {
            gp::PHASE_DOWN => match snap_fresh(c) {
                Some(s) => match gp::wm_hit_test(&s.entries[..s.count], e.x, e.y) {
                    Some(id) => {
                        c.lock = Some((e.pointer_id, id));
                        WmTarget::Win(id)
                    }
                    None => {
                        c.lock = None;
                        WmTarget::Miss
                    }
                },
                None => {
                    c.lock = None; // 无可信快照不锁（记账不命中——Q11-②）
                    WmTarget::Stale
                }
            },
            gp::PHASE_MOVE => lock_target(c),
            gp::PHASE_UP | gp::PHASE_CANCEL => {
                let target = lock_target(c);
                c.lock = None; // 解锁（UP/CANCEL 含合成取消——Q10）
                target
            }
            _ => WmTarget::Miss, // HOVER_* 留位（v1 泵不产）
        };
        match target {
            WmTarget::Win(id) => {
                c.n_hit += 1;
                c.hit_last = id;
            }
            WmTarget::Stale => c.n_stale += 1,
            WmTarget::Gone => c.n_gone += 1,
            WmTarget::Miss => c.n_miss += 1,
        }
    }

    /// WAIT 重臂发送（EBUSY → WRITABLE 10s 重臂重验——`send_rep` 同形；
    /// 其余错 = push 链 syscall 面断 loud）。发送即记在途位——应答到达前
    /// 本端禁再发（深 1 的发送侧执法，见 `WmCache::outstanding`）；并打
    /// 点在途龄（I3 悬挂判据，见 `WmCache::wait_ns`）。
    fn wm_send_wait(push: Handle, last_seen: u32) {
        // SAFETY: 单线程进程（serve/serve_poll 调用链内独占）。
        let c = unsafe { &mut *core::ptr::addr_of_mut!(WM_CACHE) };
        c.outstanding = true;
        c.wait_ns = now();
        let mut req = [0u8; 8];
        let n = gp::encode_wm_table_wait_req(&mut req, last_seen);
        send_rep(push, &req[..n]);
    }

    /// push 路应答消费：快照三态解析——`Some(Ok)` 存储 + age 打点 + **版本
    /// 推进才**立刻重臂 WAIT(new_version)（表变更恰醒一次收一张，Q17）；
    /// `Some(Err)` / `None`（1B 拒 / 畸形）= wmd 侧病——**降级记账不
    /// trap**（失败隔离：wmd 病不连坐输入服务；Q11-③ 每 10s WAIT(0)
    /// 重探测兜底闭环）。
    ///
    /// I3 配对面（自持回声环截断）：**同版本应答不重臂**——探测/强制
    /// WAIT(0) 在表安静时得到的现值应答（version == 本端已持）若照常
    /// 重臂 WAIT(现版本)，会在 wmd 侧位移仍 park 在席的旧 WAIT（后到
    /// 同版本 → 位移者现答现快照）→ 应答 → 再重臂 → 再位移……RTT 频
    /// 自持回声环（静止桌面被点燃成常转 ping-pong）。版本不变 = 表安
    /// 静，旧 parked 仍在 wmd 席上、表一变即由 bump 应答归位；本端转
    /// 入 10s 探测保活（快照每拍刷新，旁注/粘滞锁保持可用）。同版本
    /// 应答亦不清 `degraded`（防保活期超龄振荡逐拍重打 tally 行——
    /// tally 迁沿记账单源收口在本函数：版本推进 = 推送链真恢复，清位）。
    fn wm_on_reply(push: Handle, buf: &[u8], pump: &mut PointerPump) {
        // SAFETY: 单线程进程（serve 调用链内独占）。
        let c = unsafe { &mut *core::ptr::addr_of_mut!(WM_CACHE) };
        // 应答到达 = 在途 WAIT 已消费（一请求一应答——1B 拒/畸形同面，
        // 三态解析前先清位；Ok 路随重臂再置位）。任一应答同时回充悬挂
        // 单发帽（I3——强制重发按悬挂段计，见 `WmCache::forced_sent`）。
        c.outstanding = false;
        c.forced_sent = false;
        match gp::parse_wm_snapshot_rep(buf) {
            Some(Ok(snap)) if snap.disp_w == 0 || snap.disp_h == 0 => {
                println!("gui-inputd: wm 快照显示域退化（{}x{}）", snap.disp_w, snap.disp_h);
                c.probe_ns = now();
                return;
            }
            Some(Ok(snap)) => {
                if !c.logged {
                    c.logged = true;
                    println!(
                        "gui-inputd: wm 快照 v={} 窗={} 域={}x{}",
                        snap.version, snap.count, snap.disp_w, snap.disp_h
                    );
                }
                pump.set_geom(ScreenGeom {
                    w: u32::from(snap.disp_w),
                    h: u32::from(snap.disp_h),
                });
                // 版本推进才重臂/清降级（I3 回声环截断——见函数注）；
                // 首快照（本端无持有）视同推进。
                let advanced = match &c.snap {
                    Some(old) => old.version != snap.version,
                    None => true,
                };
                let v = snap.version;
                c.snap = Some(snap);
                c.born_ns = now();
                if advanced {
                    c.degraded = false;
                    wm_send_wait(push, v);
                }
            }
            Some(Err(st)) => {
                println!("gui-inputd: wm wait rep st={}", st);
                c.probe_ns = now(); // 降级态起算（10s 后 WAIT(0) 重探测）
            }
            None => {
                println!("gui-inputd: wm 快照畸形（{}B）", buf.len());
                c.probe_ns = now();
            }
        }
    }

    /// 降级态重探测（Q11-③）：快照缺席/超龄每帽值重发 WAIT(0)——**在途
    /// 门控**：WAIT 已在途（「wmd 活、表安静」健康稳态 = 唯一在途即 park
    /// 在 wmd 的那条，表一变即被应答刷新；超龄降级 Q11-② 已独立生效不
    /// 依赖探测）时禁发，防第二在途请求违反深 1 并与 wmd 单车位位移应答
    /// （后到 WAIT 现答现快照并覆盖 parked）联锁成「位移应答 → 重臂 →
    /// 再位移」自持回声环；「send 入死通道无应答 = 惰性无害」面（Q11-③
    /// 括注）因无在途不受门控。fresh→degraded 迁沿打一行旁注 tally（有
    /// 旁注才打——wmd 崩溃/推送停滞的诊断面；冷启动缺席静默）。
    ///
    /// I3 悬挂强制重发（wmd 停摆刀）：在途超 [`WAIT_HUNG_CAP_NS`]（15s
    /// = 超龄帽 + 裕量）视为悬挂（wmd 死于 WAIT 在途 / 应答被丢 ⇒ 门永
    /// 闭 ⇒ 重探测零发）——强制清 outstanding 重发一次 WAIT(0)：wmd
    /// 活则立即答现快照（版本推进即重归 park，安静表转 10s 探测保活），
    /// 死则入死通道惰性无害 + 悬挂诊断行。回声环防线双保留：短龄在途
    /// 照旧让位（上段门控）；强制重发带单发帽（`forced_sent`——本悬
    /// 挂段至多 1 次，任一应答回充），且重臂侧同版本不重臂截断
    /// （`wm_on_reply`）——强制 WAIT(0) 的现值应答若照常重臂，会在
    /// wmd 侧位移仍在席的旧 WAIT 点燃回声环。
    fn wm_probe_if_degraded(push: Handle) {
        // SAFETY: 单线程进程（serve 调用链内独占）。
        let c = unsafe { &mut *core::ptr::addr_of_mut!(WM_CACHE) };
        let t = now();
        let degraded = match &c.snap {
            Some(_) => t.saturating_sub(c.born_ns) > SNAPSHOT_STALE_CAP_NS,
            None => true,
        };
        if !degraded {
            // tally 迁沿记账的清位单源在 `wm_on_reply`（版本推进才清
            // ——I3：保活期同版本应答不清，防逐拍振荡刷 tally 行；本处
            // 只按龄早退，不动记账）。
            return;
        }
        if !c.degraded && c.n_hit + c.n_stale + c.n_gone + c.n_miss > 0 {
            println!(
                "gui-inputd: wm 快照超龄/缺席（旁注 hit={} 窗={} stale={} gone={} miss={}）",
                c.n_hit, c.hit_last, c.n_stale, c.n_gone, c.n_miss
            );
        }
        c.degraded = true;
        if c.outstanding {
            // 短龄在途让位（自持回声环防线——见函数注）。
            if t.saturating_sub(c.wait_ns) <= WAIT_HUNG_CAP_NS {
                return; // 深 1 已被在途 WAIT 占用——探测让位（见函数注）
            }
            if c.forced_sent {
                return; // 本悬挂段已强制过——单发帽，不对死通道连发
            }
            // 在途 WAIT 超 15s 无应答（安静段——桌面静止时 wmd 不回 WAIT 是
            // 设计内常态，每靴固定出现两次左右）：强制清位重发一次 WAIT(0)——
            // 修「wmd 死于 WAIT 在途 ⇒ 门永闭 ⇒ 重探测零发」。重臂侧配对截断
            // 见 `wm_on_reply`（同版本不重臂——回声环防线）。行文用安静段口气
            // （GUI 根修第二轮 V-5：旧文案「在途悬挂」读起来像卡死）。
            c.forced_sent = true;
            c.outstanding = false;
            println!(
                "gui-inputd: wm WAIT 安静段（{}s 无应答）——重发一次探测（桌面静止时属常态）",
                t.saturating_sub(c.wait_ns) / 1_000_000_000
            );
            c.probe_ns = t;
            wm_send_wait(push, 0); // 置位 outstanding + 在途龄重起
            return;
        }
        if t.saturating_sub(c.probe_ns) >= SNAPSHOT_STALE_CAP_NS {
            c.probe_ns = t;
            wm_send_wait(push, 0);
        }
    }

    /// INPUT_POLL 阻塞服务（§5.2-4）：收割 → drain，任一泵有货即应答（≤
    /// max_events 事件）；否则 1ms 步进续割，30s 帽到点 ST_EAGAIN（1B
    /// 非 OK 应答——协议烘焙线）。k ≤ 3 ≤ INPUT_EVENTS_MAX 恒可编——
    /// encode None 结构性不可达（防御 trap）。
    ///
    /// **应答批帽挂账（总攻 input 路 P1-③，本刀只记不改）**：
    /// INPUT_EVENTS_MAX 3→8 须 berry-guiproto 同步抬 INPUT_REP_MAX（现
    /// 3×80B=240B 恰顶满 244B 应答帽，8 事件需 ≥644B——协议域版本推进
    /// +新旧端协商，guiproto 是本刀域外文件不越域），落库时本函数批帽
    /// 语义零改动自然随抬（max_events 由请求侧带来，drain 已按余位截断）。
    ///
    /// GUI-5：drain 后 to_wire 前逐事件命中旁注（`wm_annotate`——内存面
    /// 不改 wire）。**步进睡改形 R2 阻断①门控**：`push != 0` 时步进睡改
    /// wait_many([push]) 可读并等（快照应答到达即醒——收割/消费恒在 serve
    /// 回环顶，本处只借它做步进钟不双消费；deadline = min(步进, 轮询死线)
    /// 防睡过 30s 帽）；**push 已可读（应答在队未被消费）时等待立即返回，
    /// 须改睡一步**（GUI 根修第二轮 V-4——否则整段 POLL 空转）；`push == 0`
    /// （rootfs 相 wmd 未起）时 thread_sleep 现形逐字节保留——wait_many 空转
    /// = 活锁自旋。
    ///
    /// `key_frame` 将已译字节构成 DEV_KEYBOARD 键帧，与指针事件同批进
    /// encode_input_events_rep；请求 max_events 截断，溢出留队下轮。
    /// 指针事件先填位、键帧补余位。键帧没有坐标手势，不做 wm_annotate。
    fn serve_poll(
        pointer: &mut Option<&mut Dev>,
        kb: &mut Option<&mut Dev>,
        pump: &mut PointerPump,
        kpump: &mut KeyPump,
        h: Handle,
        push: Handle,
        max_events: u8,
        rep: &mut [u8],
    ) {
        #[cfg(target_arch = "x86_64")]
        if pointer.is_none() && kb.is_none() {
            return ps2_poll(h, pump, kpump, max_events, rep);
        }
        let deadline = now() + POLL_BLOCK_CAP_NS;
        let mut evs = [ZERO_PE; gp::INPUT_EVENTS_MAX];
        loop {
            // 指针源缺席（键盘独走）时整段跳过——泵不被喂，drain 恒空。
            if let Some(p) = pointer.as_deref_mut() {
                harvest(&mut p.d, p.regs, pump);
            }
            if let Some(k) = kb.as_deref_mut() {
                harvest(&mut k.d, k.regs, kpump);
            }
            // 出向混排：指针事件先填位，键帧补余位（一帧一字节）。
            let k = pump.drain(&mut evs[..max_events as usize]);
            let mut total = k;
            if total < max_events as usize {
                let mut kbuf = [0u8; gp::INPUT_EVENTS_MAX];
                let m = kpump.drain(&mut kbuf[..max_events as usize - total]);
                for i in 0..m {
                    evs[total + i] = key_frame(now(), kbuf[i]);
                }
                total += m;
            }
            if total > 0 {
                let mut wes = [ZERO_WPE; gp::INPUT_EVENTS_MAX];
                for i in 0..k {
                    wm_annotate(&evs[i]);
                    wes[i] = to_wire(&evs[i]);
                }
                // 键帧旁路 wm_annotate（见函数注）。
                for i in k..total {
                    wes[i] = to_wire(&evs[i]);
                }
                match gp::encode_input_events_rep(rep, &wes[..total]) {
                    Some(n) => send_rep(h, &rep[..n]),
                    None => trap(), // ≤3 事件恒 ≤ INPUT_REP_MAX；防御面
                }
                return;
            }
            let t = now();
            if t >= deadline {
                let n = gp::encode_status_rep(rep, gp::ST_EAGAIN);
                send_rep(h, &rep[..n]);
                return;
            }
            if push != 0 {
                let items = [push];
                let sigs = [SIGNAL_READABLE];
                let mut idx = usize::MAX;
                let mut obs = 0u64;
                let s = berry_object_wait_many(
                    items.as_ptr(),
                    sigs.as_ptr(),
                    1,
                    core::cmp::min(t + POLL_STEP_NS, deadline),
                    &mut idx,
                    &mut obs,
                );
                if s == 0 {
                    // push 可读 = wmd 的快照应答在队（本处只借它做步进钟、不消费——
                    // 消费归 serve 回环顶路②）。应答不被消费就整段 POLL 恒可读，
                    // 等待每拍立即返回、收割循环空转到 30s 帽——空闲桌面每分钟约
                    // 半分钟烧满一个核（GUI 根修第二轮 V-4 实测）。可读时改睡一步，
                    // 应答留给回环顶。
                    if berry_thread_sleep(now() + POLL_STEP_NS) != 0 {
                        trap();
                    }
                }
            } else if berry_thread_sleep(t + POLL_STEP_NS) != 0 {
                trap();
            }
        }
    }

    /// 常驻服务循环（§5.2-4 调度铁律面；GUI-5 升格**两路 poll-first**）：
    /// gift 端点缺席 = 装配面缺席——诊断 + park（§5.2-5 优雅退出）。
    /// 路① input 域（既有——SUBSCRIBE/INPUT_POLL 分派零扰动；键盘第二台
    /// 收割在回环顶与 serve_poll 各一处，喂 KeyPump）→ 路② wmd
    /// 推送（WAIT 应答到达：快照存储 + age 打点 + 立刻重臂
    /// WAIT(new_version)；EBUSY 重臂 10s = `send_rep` 形）；全 EAGAIN 才
    /// wait_many n=1|2 并等（**wm_push_h()==0 → n=1 现单通道路径逐字节
    /// 保留**——rootfs 相 wmd 未起，push 项不入等待集；数组尾项 0 值随
    /// n=1 不进内核等待集）+ 心跳 tick 重臂（tick = 心跳非死线——超时
    /// 回环顶重查 used 环后重臂续等；v1 设备无可等待内核对象，「设备项
    /// 条件化入列」由 tick 兜底执行）。
    fn serve(
        pointer: Option<&mut Dev>,
        kb: Option<&mut Dev>,
        pump: &mut PointerPump,
        kpump: &mut KeyPump,
    ) -> ! {
        let h = gift2_h();
        if h == 0 {
            println!("gui-inputd: gift 端点缺席（input 域通道未授）；park");
            berry_libc::park();
        }
        // GUI-5：wmd 推送客户端端（0 = wmd 未起——两路面/旁注/超龄探测
        // 全门控在此值上）。
        let push = wm_push_h();
        if push != 0 {
            // 冷启动 WAIT(0)：wmd version 恒 ≥1（空表初始化即 ≥1）→ 立即
            // 答现快照；此后每次应答到达即重臂（park-应答-park 循环 = 表
            // 变更推送的串行 RPC 建模，§8-①）。
            wm_send_wait(push, 0);
        }
        let mut msg = [0u8; 256];
        let mut rep = [0u8; gp::INPUT_REP_MAX];
        // recv 收口容量 4（协议随行 handle 定值 0 + 富余——P6 A-4 纪律：
        // 恰按定值收时垃圾消息的容量不足 -EINVAL 会误入 trap 杀服务）
        let mut hs = [0 as Handle; 4];
        // push 路收口同口径（快照应答零随行 + 富余）
        let mut phs = [0 as Handle; 4];
        let mut sub_delivery: Option<u8> = None;
        // serve 内 pointer / kb 以 `&mut Option<&mut Dev>` 持有（serve_poll 每次取
        // 重借用，回环顶的收割面共用同一门控；pointer 为 None = 没有指针设备，
        // 键盘独走）。
        let mut pointer = pointer;
        let mut kb = kb;
        // 观测面 tally 计数（纯旁路零控制流改动）：harvest_total = 收割喂
        // 泵累计——两台泵各自的自由运行 u16 `harvested` 游标按回环顶快照
        // wrapping 对账推进量（serve 回环顶与 serve_poll 两处收割在回环顶
        // 统一收口；回环一拍内推进 < 65536 是速率假设非结构保证——环深
        // 64 不封顶（收割即回挂、设备可边产边收），设备产率 × 30s 帽
        // ≪ 65536 时 u16 回绕无损；宿主持续洪灌（≥ ~2185 事件/s × 30s）
        // 才会失真少计，纯观测面无控制流影响）；
        // polls_served = serve_poll 完成累计；e 字段读 [`SEND_EBUSY`]；q
        // 字段 = 两泵待取深（pub `pending()`——lib 只读不改）。行缺席 =
        // 环停转，行在场而计数冻结 = 收割/应答停（见 [`TALLY_PERIOD_NS`]）。
        let mut harvest_total: u64 = 0;
        let mut polls_served: u64 = 0;
        let mut tally_n: u64 = 0;
        let mut last_tally_ns = now();
        let mut h_pt_prev = pointer.as_ref().map_or(0, |p| p.d.harvested);
        let mut h_kb_prev = kb.as_ref().map_or(0, |k| k.d.harvested);
        // 键队列丢新的即时代码面（帽 KEY_DROP_LOG_MAX 行；累计数另进每拍 tally 的 kd=）：
        // 丢键要在生产串口上当场看得见，不等 60 秒一拍。
        let mut kb_drop_prev = kpump.dropped_bytes();
        let mut kb_drop_lines = 0u32;
        loop {
            // 空闲期收割（tick 心跳消费点）；指针源缺席时跳过。
            if let Some(p) = pointer.as_deref_mut() {
                harvest(&mut p.d, p.regs, pump);
            }
            if let Some(k) = kb.as_deref_mut() {
                // 第二台收割喂 KeyPump（键盘 eventq——同 tick 心跳消费点）
                harvest(&mut k.d, k.regs, kpump);
            }
            let kb_drop_now = kpump.dropped_bytes();
            if kb_drop_now > kb_drop_prev {
                let n = kb_drop_now - kb_drop_prev;
                kb_drop_prev = kb_drop_now;
                kb_drop_lines += 1;
                if kb_drop_lines <= KEY_DROP_LOG_MAX {
                    println!("gui-inputd: key queue full, newest dropped x{n}");
                }
            }
            // 观测面对账（上一拍以来两泵游标推进——含 serve_poll 内收割）。
            if let Some(p) = pointer.as_ref() {
                harvest_total =
                    harvest_total.wrapping_add(p.d.harvested.wrapping_sub(h_pt_prev) as u64);
                h_pt_prev = p.d.harvested;
            }
            if let Some(k) = kb.as_ref() {
                harvest_total =
                    harvest_total.wrapping_add(k.d.harvested.wrapping_sub(h_kb_prev) as u64);
                h_kb_prev = k.d.harvested;
            }
            let t_now = now();
            if t_now.saturating_sub(last_tally_ns) >= TALLY_PERIOD_NS {
                last_tally_ns = t_now;
                tally_n += 1;
                // SAFETY: 单线程进程独占（send_rep 写面同进程串行——
                // WM_CACHE 同款面）。
                // SAFETY: 单线程串行读（写点 :707 同为非 volatile——两侧
                // 对称；单侧 volatile 无意义，对抗审查 P3 裁定）。
                let ebusy = unsafe { *core::ptr::addr_of!(SEND_EBUSY) };
                println!(
                    "gui-inputd: tally h={} p={} e={} q={}/{} kd={}",
                    harvest_total, polls_served, ebusy, pump.pending(), kpump.pending(),
                    kpump.dropped_bytes()
                );
                if tally_n % 10 == 0 {
                    // 每 10 拍附 wm 面一行（降级/在途/强发三布尔的 0/1 串）。
                    // SAFETY: 单线程进程（serve 独占——WM_CACHE 同款面）。
                    let c = unsafe { &*core::ptr::addr_of!(WM_CACHE) };
                    println!(
                        "gui-inputd: tally wm=d{}o{}f{}",
                        c.degraded as u8, c.outstanding as u8, c.forced_sent as u8
                    );
                }
            }
            // —— 路①：input 域（既有分派零扰动）
            let mut nb = msg.len();
            let mut nh = hs.len();
            let s = berry_channel_recv(h, msg.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh);
            if s == 0 {
                // 随行 handle 分流（P6 A-4）：协议定值 0——非 0 恒 ST_BAD 不
                // trap；收到的礼貌关闭（EBUSY 类有界泄漏容错）
                if nh != 0 {
                    for i in 0..nh {
                        let _ = berry_handle_close(hs[i]);
                    }
                    let n = gp::encode_status_rep(&mut rep, gp::ST_BAD);
                    send_rep(h, &rep[..n]);
                    continue;
                }
                if nb == 0 {
                    let n = gp::encode_status_rep(&mut rep, gp::ST_BAD);
                    send_rep(h, &rep[..n]);
                    continue;
                }
                match msg[0] {
                    gp::OP_INPUT_SUBSCRIBE => match gp::parse_input_sub_req(&msg[..nb]) {
                        Some(dv) => {
                            // v0 服务端按 BATCHED 对待 IMMEDIATE（协议许可）；
                            // delivery 透传面——泵本体不消费（lib 注）
                            if sub_delivery != Some(dv) {
                                println!("gui-inputd: delivery={}（v0 按 BATCHED 对待）", dv);
                                sub_delivery = Some(dv);
                            }
                            let n = gp::encode_status_rep(&mut rep, gp::ST_OK);
                            send_rep(h, &rep[..n]);
                        }
                        None => {
                            let n = gp::encode_status_rep(&mut rep, gp::ST_BAD);
                            send_rep(h, &rep[..n]);
                        }
                    },
                    gp::OP_INPUT_POLL => match gp::parse_input_poll_req(&msg[..nb]) {
                        Some(max) => {
                            serve_poll(&mut pointer, &mut kb, pump, kpump, h, push, max, &mut rep);
                            // 观测面：serve_poll 完成计数（含 ST_EAGAIN 帽
                            // 到点形——完成即计，与应答内容无关）。
                            polls_served += 1;
                        }
                        None => {
                            let n = gp::encode_status_rep(&mut rep, gp::ST_BAD);
                            send_rep(h, &rep[..n]);
                        }
                    },
                    // 波3-件⑥：软键盘/注入源与真实输入同一事件面——喂
                    // **KeyPump**（virtio-keyboard 同泵；出向与指针事件在
                    // serve_poll 同批混排 drain）：
                    // - DEV_KEYBOARD：1B Linux keycode（softime 词汇——
                    //   berry-softime KEY_* 冻结值，非 BerryOS 私码）过表
                    //   翻译，批形态与真机键批同构（press+SYN+release+SYN
                    //   ——修正键码则只动位不出向，语义同真机）；
                    // - DEV_TEXT：ASCII 串逐字节 post_char 直喂出向——
                    //   **不走 EV_KEY code 面**（旧实现 `code: b as u16`
                    //   把 ASCII 直当 Linux 码 = 码域碰撞形态：'a'=97 撞
                    //   KEY_RIGHTCTRL，本刀消灭）。
                    gp::OP_INPUT_INJECT => match gp::parse_input_inject_req(&msg[..nb]) {
                        Some((dk, payload)) if dk == gp::DEV_KEYBOARD && !payload.is_empty() => {
                            let ts = now();
                            let code = payload[0] as u16;
                            kpump.feed(gui_inputd::RawInputEvent {
                                ts_ns: ts,
                                ev_type: vio::input::EV_KEY,
                                code,
                                value: 1,
                            });
                            kpump.feed(gui_inputd::RawInputEvent {
                                ts_ns: ts,
                                ev_type: vio::input::EV_SYN,
                                code: vio::input::SYN_REPORT,
                                value: 0,
                            });
                            kpump.feed(gui_inputd::RawInputEvent {
                                ts_ns: ts,
                                ev_type: vio::input::EV_KEY,
                                code,
                                value: 0,
                            });
                            kpump.feed(gui_inputd::RawInputEvent {
                                ts_ns: ts,
                                ev_type: vio::input::EV_SYN,
                                code: vio::input::SYN_REPORT,
                                value: 0,
                            });
                            let n = gp::encode_status_rep(&mut rep, gp::ST_OK);
                            send_rep(h, &rep[..n]);
                        }
                        Some((dk, payload)) if dk == gp::DEV_TEXT && !payload.is_empty() => {
                            for &b in payload {
                                kpump.post_char(b);
                            }
                            let n = gp::encode_status_rep(&mut rep, gp::ST_OK);
                            send_rep(h, &rep[..n]);
                        }
                        _ => {
                            let n = gp::encode_status_rep(&mut rep, gp::ST_BAD);
                            send_rep(h, &rep[..n]);
                        }
                    },
                    _ => {
                        // input 域只此两 op——未知 op 拒面（不 trap）
                        let n = gp::encode_status_rep(&mut rep, gp::ST_BAD);
                        send_rep(h, &rep[..n]);
                    }
                }
                continue;
            }
            if s != BERRY_ERR_AGAIN {
                println!("gui-inputd: recv 失败 {}", s);
                trap(); // 真链断 loud（错误码自理自陷只死自己）
            }
            // —— 路②：wmd 推送（push 端在席才走——0 时零新行零行为，
            // rootfs 相标记面零漂移的构造保证）
            if push != 0 {
                let mut nb = msg.len();
                let mut nh = phs.len();
                let s =
                    berry_channel_recv(push, msg.as_mut_ptr(), &mut nb, phs.as_mut_ptr(), &mut nh);
                if s == 0 {
                    // 快照应答零随行（协议面）——非 0 礼貌关闭（P6 A-4 同款）
                    if nh != 0 {
                        for i in 0..nh {
                            let _ = berry_handle_close(phs[i]);
                        }
                    }
                    wm_on_reply(push, &msg[..nb], pump);
                    continue;
                }
                if s != BERRY_ERR_AGAIN {
                    println!("gui-inputd: push recv 失败 {}", s);
                    trap(); // push 链 syscall 面断——真链断 loud
                }
                // 降级态重探测（Q11-③：缺席/超龄每帽值重发 WAIT(0)）
                wm_probe_if_degraded(push);
            }
            // GUI-4 段②占位（无代码）：PM 交互脉冲——输入事件到达即向
            // PM 服务投交互 hint（提频投票）的缝留这里。候选点三（GUI-5
            // §3 #10 口径）：serve 循环 20ms tick / EV_SYN 收批点 / wm
            // 快照到达点。**GUI 只投票不设频**（GUI 规划 GUI-4 行裁决：
            // PM 仍唯一决策者）；v1 无 PM 服务面，本刀零代码零标记——
            // GUI-6/+ 落地时回填。
            // 空闲合法态：阻塞等下个请求；tick = 心跳非死线——超时
            // 回环顶重查 used 环后重臂续等（P6 A-3 echo 同款）
            let items = [h, push];
            let sigs = [SIGNAL_READABLE, SIGNAL_READABLE];
            let n = if push != 0 { 2 } else { 1 };
            let mut idx = usize::MAX;
            let mut obs = 0u64;
            let _ = berry_object_wait_many(
                items.as_ptr(),
                sigs.as_ptr(),
                n,
                now() + SVC_TICK_NS,
                &mut idx,
                &mut obs,
            );
        }
    }

    #[cfg(target_arch = "x86_64")]
    fn ps2_serve() -> ! {
        if gift2_h() == 0 {
            eprintln!("gui-inputd: no PS/2 grant; park");
            berry_libc::park();
        }
        println!("gui-inputd: up ps2-window-console keyboard");
        let mut pointer = PointerPump::new_relative(
            ScreenGeom { w: SCREEN_W, h: SCREEN_H }, gp::DELIVERY_BATCHED);
        serve(None, None, &mut pointer, &mut KeyPump::new())
    }

    // The existing decoder already produced a translated byte. Do not feed
    // this through EV_KEY a second time or expose a synthetic input device.
    #[cfg(target_arch = "x86_64")]
    fn ps2_poll(
        h: Handle,
        pump: &mut PointerPump,
        kpump: &mut KeyPump,
        max_events: u8,
        rep: &mut [u8],
    ) {
        let source = berry_libc::io::stdin_h();
        let mut key = None;
        // A previous packet may have produced more than the caller's batch
        // cap. Drain that existing pointer queue before waiting on stdin.
        if pump.pending() == 0 && kpump.pending() == 0 {
            let mut observed = 0;
            let mut buf = [0u8; 256];
            let (mut nb, mut nh) = (buf.len(), 0);
            if berry_object_wait_one(source, SIGNAL_READABLE, now() + POLL_BLOCK_CAP_NS, &mut observed) == 0
                && berry_channel_recv(source, buf.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh) == 0
                && nh == 0
            {
                match nb {
                    1 => key = Some(buf[0]),
                    3 => {
                        let ts = now();
                        if let Some(packet) = parse_ps2_aux_packet(&buf[..nb]) {
                            println!(
                                "gui-inputd: ps2 aux dx={} dy={} buttons={}",
                                packet.dx, packet.dy, packet.buttons
                            );
                            if packet.dx != 0 {
                                pump.feed(RawInputEvent {
                                    ts_ns: ts,
                                    ev_type: vio::input::EV_REL,
                                    code: gui_inputd::REL_X,
                                    value: packet.dx,
                                });
                            }
                            if packet.dy != 0 {
                                pump.feed(RawInputEvent {
                                    ts_ns: ts,
                                    ev_type: vio::input::EV_REL,
                                    code: gui_inputd::REL_Y,
                                    value: packet.dy,
                                });
                            }
                            for (code, mask) in [
                                (vio::input::BTN_LEFT, gp::BUTTON_L),
                                (vio::input::BTN_RIGHT, gp::BUTTON_R),
                                (vio::input::BTN_MIDDLE, gp::BUTTON_M),
                            ] {
                                pump.feed(RawInputEvent {
                                    ts_ns: ts,
                                    ev_type: vio::input::EV_KEY,
                                    code,
                                    value: if packet.buttons & mask != 0 { 1 } else { 0 },
                                });
                            }
                            pump.feed(RawInputEvent {
                                ts_ns: ts,
                                ev_type: vio::input::EV_SYN,
                                code: vio::input::SYN_REPORT,
                                value: 0,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }

        let mut evs = [ZERO_PE; gp::INPUT_EVENTS_MAX];
        let cap = max_events as usize;
        let pointer_n = pump.drain(&mut evs[..cap]);
        let mut total = pointer_n;
        if total < cap {
            if let Some(byte) = key {
                evs[total] = key_frame(now(), byte);
                total += 1;
            } else {
                let mut kbuf = [0u8; gp::INPUT_EVENTS_MAX];
                let n = kpump.drain(&mut kbuf[..cap - total]);
                for i in 0..n {
                    evs[total + i] = key_frame(now(), kbuf[i]);
                }
                total += n;
            }
        }
        let n = if total == 0 {
            gp::encode_status_rep(rep, gp::ST_EAGAIN)
        } else {
            let mut wire = [ZERO_WPE; gp::INPUT_EVENTS_MAX];
            for i in 0..pointer_n {
                wm_annotate(&evs[i]);
                wire[i] = to_wire(&evs[i]);
            }
            for i in pointer_n..total {
                wire[i] = to_wire(&evs[i]);
            }
            gp::encode_input_events_rep(rep, &wire[..total]).unwrap_or_else(|| trap())
        };
        send_rep(h, &rep[..n]);
    }
}
