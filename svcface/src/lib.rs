//! berry-svcface —— SVC 入口锁类位集与号→锁类注册表纯函数面（W3-Q67）。
//!
//! **动机**：SVC 入口锁类分档（S-3c c-2c slice 2b 起）的六类位集常量与
//! 45 号注册表此前只活在两处——`kern_lock.rs` 常量 + `kernel/src/syscall.rs`
//! `install()` 的 `reg()` 字面量表。HAL/内核 crate 只 aarch64-unknown-none
//! 可编，host 测不可达：类位集与 sched `HELD_*` 的**位镜像一致性**（bit1=SQ
//! 0x02 / bit2=RQ0 0x04 / bit3=RQ1 0x08 / bit4=REAPQ 0x10 / bit5=TABLE 0x20）
//! 此前只有 kernel main 编译期断言执法（aarch64-only），「实装号 NONE 归零
//! 律」「默认槽/越界号唯一 NONE 面」零 host 钉板。本 crate 把类常量与
//! 号→类注册表按值域抽成纯函数 + 表驱动 host 测试，HAL 侧消费同一常量
//! （零第二实现——抽离即唯一事实源，非镜像；sliceface/chanface 同款纪律）。
//!
//! 抽离面（与 HAL/kernel 侧逐字对齐，改这里的语义 = 改 SVC 派发行为）：
//! - [`SVC_CLASS_NONE`]/[`SVC_CLASS_TABLE`]/[`SVC_CLASS_SQ_RQ_TABLE`]/
//!   [`SVC_CLASS_SQ_RQ`]/[`SVC_CLASS_RQ_TABLE`]/[`SVC_CLASS_ALL`]：六类
//!   位集常量单源（自 `kern_lock.rs` 迁此，HAL `pub use` re-export——
//!   kernel main 断言与 HAL 内部用点零改动）。
//! - [`HELD_SQ_BIT`]/[`HELD_RQ0_BIT`]/[`HELD_RQ1_BIT`]/[`HELD_REAPQ_BIT`]/
//!   [`HELD_TABLE_BIT`]：sched `task.rs` HELD_* 位值的**判据面镜像**（非
//!   第二实现——host 侧拿不到 berry-sched，此处钉「类位集对 sched 位值的
//!   组装律」，与 kernel main.rs 编译期断言同一语义的 host 可测形）。
//! - [`HELD_STATE_BITS`]/[`svc_exit_clean`]/[`svc_hook_clean`]：结构锁窗出口
//!   与退出钩子入口的清账律——只比锁位，两位状态位（冻结、限流）不计（判据
//!   面镜像的延伸：哪些位是锁、哪些位不是）。
//! - [`REGISTRY`]：在册号注册表（`(nr, class)` 对——与 kernel `install()`
//!   逐行对应；`0x83 policy_bind` 字面量号同款入册。对应律由宿主测试
//!   `registry_mirrors_kernel_install_no_omission` 执法：直接读内核源码里的
//!   `reg()` 表对拍，漏一行、多一行、错一类都红）。
//! - [`class_of_in`]/[`nrs_unique_in`]/[`none_class_audited_in`]/[`classes_legal_in`]：
//!   四条律的表参形（host 对抗测试往里喂敌意表；无参的 [`class_of`]/[`nrs_unique`]/
//!   [`none_class_audited`]/[`classes_legal`] 是它们作用在 [`REGISTRY`] 上的简写）。
//! - [`class_of`]：号→类查询——注册表线性扫（扫在册项，boot 期注册语义的
//!   纯投影：与 HAL `install()` 同律**后写覆盖前写**；**未注册号 →
//!   [`SVC_CLASS_NONE`]**，与 HAL 派发表默认槽 `(sys_unimplemented, NONE)`
//!   全表初始化同一律）。
//! - [`NONE 号后继审计律`]由 [`none_class_audited`] 执法：在册 NONE 实装
//!   号集恰等 [`NONE_DOWNGRADED_NRS`] 白名单（W3-Q100 起 0x61/0x40/0x87
//!   过 §A115 四问 PT 锁后继审计降档——copy 链 §A113 读者义务已由
//!   per-AS PT 锁同窗接管；白名单外 NONE 实装号即违规）。
//!
//! 物理臂留壳（本面不钉的）：HAL `SYSCALLS` static mut 派发表本体、boot
//! 单线程 `install()` 写入、dispatch 只读快照——那是「表怎么填」的机械，
//! 本面钉「表该是什么」的数定律。

#![cfg_attr(not(test), no_std)]

/// NONE（0x00）= 零锁零槽直达 handler。未注册/未实现/越界号默认；实装
/// 号须过 §A115 四问 PT 锁后继审计才可落此档（W3-Q100 首批三平凡号
/// 0x61/0x87/0x40——copy 链 §A113 读者义务已由 per-AS PT 锁同窗接管〔S-4
/// 4-2〕，KL 再无剩余义务；归零律退役为后继审计律，见 [`none_downgraded_nrs`]）。
pub const SVC_CLASS_NONE: u8 = 0x00;
/// 纯表号（vmo/vmar 一族 + attr/join/suspend/power/policy 等）：仅 KL。
pub const SVC_CLASS_TABLE: u8 = 0x20;
/// wait/send 族（0x01/0x04/0x05/0x06/0x52/0x53/0x21/0x23/0x24）与 start 双号
/// （0x32/0x35——入环之后的优先级继承全图重推要进 SQ 窗；handler 内窗自取
/// 违七层冻结序，整号升档与 0x84 同律）：SQ+RQ+表。
pub const SVC_CLASS_SQ_RQ_TABLE: u8 = 0x2E;
/// thread_sleep 单号（0x37）：SQ+RQ 双核升序、无表无 KL（slice 3-1a 降档）。
pub const SVC_CLASS_SQ_RQ: u8 = 0x0E;
/// thread_yield 单号（0x3F）：RQ 双核升序 + 表（start 双号原在此档）。
pub const SVC_CLASS_RQ_TABLE: u8 = 0x2C;
/// 全谱（0x33/0x36/0x3B + create 族 0x31/0x34/0x51/0x54）。
pub const SVC_CLASS_ALL: u8 = 0x3E;

// ---- sched HELD_* 位值镜像（判据面） ----
// 位值与 `sched/src/task.rs` HELD_* 恒等（kernel main.rs 编译期断言执法
// 的 host 可测形——本 crate 不依赖 berry-sched，位值在此冻结钉板；两侧
// 漂移 = main 断言红 + 此处镜像测红双执法）。

/// SLEEPQ 持有位（sched `HELD_SQ = 1 << 1`）。
pub const HELD_SQ_BIT: u8 = 1 << 1;
/// CPU0 runqueue 持有位（sched `HELD_RQ0 = 1 << 2`）。
pub const HELD_RQ0_BIT: u8 = 1 << 2;
/// CPU1 runqueue 持有位（sched `HELD_RQ1 = 1 << 3`）。
pub const HELD_RQ1_BIT: u8 = 1 << 3;
/// REAPQ 持有位（sched `HELD_REAPQ = 1 << 4`）。
pub const HELD_REAPQ_BIT: u8 = 1 << 4;
/// 表锁持有位（sched `HELD_TABLE = 1 << 5`）。
pub const HELD_TABLE_BIT: u8 = 1 << 5;

/// `held_locks` 里的两位**状态位**（bit6 冻结、bit7 限流）——不是锁。位值的
/// 单源在 `berry-ringface`（`HELD_FROZEN` / `HELD_THROTTLE`，`sched/src/task.rs`
/// 再导出）；本面不依赖它，按位值钉在这里，ktest `SVWX-K` 对拍两处恒等。
pub const HELD_STATE_BITS: u8 = 0xC0;

/// 系统调用结构锁窗出口的清账判据（`sched::svc_window` 出口的诊断行与
/// 调试断言共用）：**锁位**须恰等于声明类——多一位是越类持有或泄漏，少一位
/// 是提前放锁（内层退化窗不触位，出口不等于声明就是有锁走错了路）。
///
/// 两位状态位不参与。它们不是锁，而且可以在系统调用体中间变。系统调用体
/// 全程屏蔽中断，只有 send/recv 拷贝段的局部解蔽窗里 tick 进得来：tick 的带
/// 记账越线当拍，`throttle_all` 扫环给同带成员置限流位，当前任务也在环上
///（环锁的持有位已置，非阻塞取窗退化放行）。另一路不用解蔽：体内任一次
/// 任务语境的出选扫描——快路唤醒后的直切探测、段出口检查点——逐节点
/// `lazy_enforce`，带已在限流中就给还没补位的当前任务补上限流位。deadline
/// 任务片燃尽的预算限流在 `Fair::tick` 里置位；多核下对核的 suspend 置
/// 冻结位同理。带着状态位走出系统调用是合法的：出口清位本来就按位清
///（`held_locks &= !class`），状态位留着走。出口若比整字节，一枚恰被限位
/// 的任务就把内核停机（2026-12-05 二十轮门第 18 轮实抓：`held=0xAE
/// class=0x2E`——日志分不清是哪一路写的位）。
pub const fn svc_exit_clean(held_locks: u8, class: u8) -> bool {
    held_locks & !HELD_STATE_BITS == class
}

/// 退出钩子入口断言的清账判据（sched 的退出链在进退出钩子之前过它）：钩子
/// 须在结构锁窗之外进——`held_locks` 的锁位须全在声明类 `svc_mask` 之内
///（声明类 = 系统调用入口预取、合法携带过此点的那些位），越类的结构位是
/// 泄漏。表锁位随调用语境可置（系统调用包络、内核任务直调包络）不诊；两位
/// 状态位同 [`svc_exit_clean`] 不计——在 EL0 被限位的任务转头调
/// `process_exit`，状态位会一路带进全谱死亡路径，比整字节就在这里停机
///（`exit hook: structural lock bit beyond declared class`，与出口断言同族的
/// 既有面）。
pub const fn svc_hook_clean(held_locks: u8, svc_mask: u8) -> bool {
    held_locks & !svc_mask & !HELD_TABLE_BIT & !HELD_STATE_BITS == 0
}

/// 类位集按 sched HELD_* 位值组装（组装律单源——kernel main.rs 六断言
/// 的函数形）：TABLE = 仅表位；SQ_RQ = SQ+RQ0+RQ1；RQ_TABLE = RQ 双 + 表；
/// SQ_RQ_TABLE = 前者并 SQ；ALL = 全五位。REAPQ 位只在 ALL 出现（实装
/// 类无一单独取 REAPQ——kill/exit 链经全谱包络）。
pub const fn assembled_class(sq: bool, rq0: bool, rq1: bool, reapq: bool, table: bool) -> u8 {
    let mut v = 0u8;
    if sq {
        v |= HELD_SQ_BIT;
    }
    if rq0 {
        v |= HELD_RQ0_BIT;
    }
    if rq1 {
        v |= HELD_RQ1_BIT;
    }
    if reapq {
        v |= HELD_REAPQ_BIT;
    }
    if table {
        v |= HELD_TABLE_BIT;
    }
    v
}

/// 号→锁类注册表：与 kernel `syscall.rs install()` 的 `reg()` 表逐行
/// 对应（改 kernel 落类 = 同步改此表——host 钉板即执法面）。号值 = ABI
/// v1/v3 真号（abi_gen NR_* / 0x83 字面量）。
pub const REGISTRY: &[(u8, u8)] = &[
    // —— SQ+RQ+TABLE（0x2E）：wait/send 族（wake→enqueue 双结构窗 + 表）；handle_duplicate 例外仅表——
    (0x01, SVC_CLASS_SQ_RQ_TABLE), // handle_close（close→block 潜在睡眠面）
    (0x02, SVC_CLASS_TABLE),       // handle_duplicate
    (0x03, SVC_CLASS_SQ_RQ_TABLE), // handle_replace（F1：内含 close 臂——release_handle 触 wake 面，与 0x01 同律升档）
    (0x04, SVC_CLASS_SQ_RQ_TABLE), // object_wait_one
    (0x05, SVC_CLASS_SQ_RQ_TABLE), // object_wait_many
    (0x06, SVC_CLASS_SQ_RQ_TABLE), // object_signal
    // —— NONE：clock_read（0x61，W3-Q100 自 TABLE 降档）——CNTVCT/CNTFRQ
    //    硬件读 + rtc 注入面（EPOCH_S/BOOT_MONO_NS Relaxed 原子，无锁需
    //    求）零共享串行面；出参 copy_out_u64 链 = §A113 读者面，S-4 4-2 起
    //    走查与 store 同一 per-AS PT 锁窗（跨核 unmap/protect 写者同窗互
    //    斥）——KL 后继义务已偿清，§A115 四问复审落 NONE（03 号审计机会二）。
    (0x61, SVC_CLASS_NONE),       // clock_read（PT 锁后继审计——W3-Q100 降档）
    // —— TABLE（0x20，仅 KL）：vmo/vmar 一族（S-4 4-2 自 ALL 降档，§A115）——
    (0x11, SVC_CLASS_TABLE), // vmo_create
    (0x12, SVC_CLASS_TABLE), // vmo_commit
    (0x13, SVC_CLASS_TABLE), // vmo_decommit
    (0x14, SVC_CLASS_TABLE), // vmo_read
    (0x15, SVC_CLASS_TABLE), // vmo_write
    (0x1A, SVC_CLASS_TABLE), // vmo_get_size
    (0x1B, SVC_CLASS_TABLE), // vmo_get_phys
    (0x1C, SVC_CLASS_TABLE), // vmo_cache_op（35 号件 F0-4 非一致 DMA 缓存维护）
    (0x16, SVC_CLASS_TABLE), // vmar_map
    (0x17, SVC_CLASS_TABLE), // vmar_unmap
    (0x18, SVC_CLASS_TABLE), // vmar_protect
    (0x19, SVC_CLASS_TABLE), // vmar_allocate
    // —— SQ+RQ+TABLE：pager 供给三号（阻塞收货 + 唤 faulter + 双表门控）——
    (0x21, SVC_CLASS_SQ_RQ_TABLE), // pager_supply_pages
    (0x23, SVC_CLASS_SQ_RQ_TABLE), // pager_supply_mapped
    (0x24, SVC_CLASS_SQ_RQ_TABLE), // pager_supply_mapped_table
    // —— 生命周期族 ——
    (0x31, SVC_CLASS_ALL),       // process_create（+P3-3 per-parent 配额面）
    (0x32, SVC_CLASS_SQ_RQ_TABLE), // process_start（入环后重推优先级继承，进 SQ 窗）
    (0x33, SVC_CLASS_ALL),       // process_exit（-> ! 舞蹈收口）
    (0x34, SVC_CLASS_ALL),       // thread_create
    (0x35, SVC_CLASS_SQ_RQ_TABLE), // thread_start（同上）
    (0x36, SVC_CLASS_ALL),       // thread_exit（-> !）
    (0x37, SVC_CLASS_SQ_RQ),     // thread_sleep（slice 3-1a 降档：纯睡眠面）
    (0x63, SVC_CLASS_SQ_RQ),     // timer_set（Wave 2CJ：timer slack 三元组——同 0x37 纯睡眠面）
    (0x64, SVC_CLASS_SQ_RQ_TABLE), // process_stats（CP-14 stats 查询面：三并集聚合 + 表门控）
    (0x65, SVC_CLASS_TABLE),       // power_cap_commit（CP-10 PM governor 写面首刀：表门控 + DVFS 原子写）
    (0x66, SVC_CLASS_TABLE),       // power_uclamp_commit（CP-10 PM governor 剩余件：表门控 + 调度原子写）
    (0x3A, SVC_CLASS_TABLE),     // process_get_exit_code
    (0x3B, SVC_CLASS_ALL),       // process_terminate（kill 链同 fault 面）
    (0x83, SVC_CLASS_TABLE),     // policy_bind（S6-b：copy_from_user + SNAPS 单写者）
    (0x88, SVC_CLASS_TABLE),     // power_off（桌面UX刀D：保守档）
    (0x89, SVC_CLASS_TABLE),     // cprng_draw（Wave 0 W0-8c：ChaCha20 CSPRNG 抽取 + copy_to_user）
    // —— attr/suspend/yield ——
    (0x3C, SVC_CLASS_TABLE),      // sched_setattr
    (0x3D, SVC_CLASS_TABLE),      // sched_getattr
    (0x3E, SVC_CLASS_SQ_RQ_TABLE), // process_suspend（Wave 0 W0-5 / S09：freeze/thaw 扫 SLEEPQ+RQ0+RQ1 须正序预取）
    (0x3F, SVC_CLASS_RQ_TABLE),   // thread_yield（pick/requeue + 切换舞蹈）
    // —— NONE：CP-08 util 快照读（0x40，W3-Q100 自 TABLE 降档）——EWMA 槽
    //    Relaxed 原子读零共享串行面（统计信号无序角色，同 LB_TICKS 先例）；
    //    copy_to_user 链 = §A113 读者面，S-4 4-2 起 per-AS PT 锁同窗——
    //    §A115 四问复审落 NONE（同 0x61/0x87）。
    (0x40, SVC_CLASS_NONE),      // sched_util_snapshot（W3-Q100 降档）
    // —— TABLE：cbox 刀 1 排液（0x42——黑匣子快照表读，copy_out 读者面 §A113）——
    (0x42, SVC_CLASS_TABLE),      // cbox_drain
    (0x43, SVC_CLASS_TABLE),      // boot_event（开机双模式：授予臂走表三门控——Thread 持 SET_POLICY 或 Process 持 MANAGE；投递臂零锁）
    (0x44, SVC_CLASS_TABLE),      // process_pledge（API 1 防绕过底座：进程 syscall_mask 单调收紧与 svc 跳板锁）
    // —— channel/event 族 ——
    (0x51, SVC_CLASS_ALL),          // channel_create
    (0x52, SVC_CLASS_SQ_RQ_TABLE),  // channel_send
    (0x53, SVC_CLASS_SQ_RQ_TABLE),  // channel_recv
    // W3-Q97 批量 recv（机会五）：锁类与单发 recv 完全同面（同
    // caller_table/get_raw/PT 窗/wake_matching），同类挂法。
    (0x57, SVC_CLASS_SQ_RQ_TABLE),  // channel_recv_n
    (0x54, SVC_CLASS_ALL),          // event_create
    // —— 信号面（A7-4：0x86 表查 + pending 原子；0x87 W3-Q100 降 NONE）——
    (0x86, SVC_CLASS_TABLE), // signal_send
    // —— NONE：signal_take（0x87，W3-Q100 自 TABLE 降档）——pending 取走
    //    swap(0) Relaxed 原子零锁需求；出参 copy_out_u64 链 = §A113 读者面，
    //    S-4 4-2 起 per-AS PT 锁同窗——§A115 四问复审落 NONE（同 0x61）。
    (0x87, SVC_CLASS_NONE), // signal_take（W3-Q100 降档）
    // —— TABLE：G2 刀 7 受限态原语双号（0x4A/0x4B）——v2 在册未实现桩，
    //    恒返 -ENOTSUP（TABLE：abi_gen 常量面走查；v2 号位——abi_gen 常量层
    //    只产 v1/1.1 行，字面量挂同 0x83 先例）。
    (0x4A, SVC_CLASS_TABLE), // restricted_enter（G2 刀 7 桩）
    (0x4B, SVC_CLASS_TABLE), // restricted_kick（G2 刀 7 桩）
    // —— TABLE：G2 刀 10 Hypervisor MicroVM 三号（0x77/0x78/0x79）——
    //    v2 在册未实现桩，恒返 -ENOTSUP（QEMU TCG 无 EL2；真机 EL2 面归
    //    后续刀）。
    (0x77, SVC_CLASS_TABLE), // guest_create（G2 刀 10 桩）
    (0x78, SVC_CLASS_TABLE), // vcpu_create（G2 刀 10 桩）
    (0x79, SVC_CLASS_TABLE), // vcpu_run（G2 刀 10 桩）
    // —— SQ+RQ+TABLE（0x2E）：阶段五遥测环读（0x84——copy_out 读者面
    // §A113 保留叠加；进程账读口 op4 刀整号滚类 TABLE→SQ_RQ_TABLE：op=4
    // 任务集三并集遍历需 SQ+RQ0+RQ1 终态正序预取，thread_sleep 0x37 无 KL
    // 改 SQ 在案 KL 窗裸走有撕链面、持 KL 取结构锁违七层冻结序——入口
    // 整号改类 = 唯一合法构式，op=0..3 连坐 = 入口多三对无争用 TTAS）——
    (0x84, SVC_CLASS_SQ_RQ_TABLE), // telemetry_open
];

/// 号→入口锁类的表参形：自表尾向前扫，**后写覆盖前写**——与 HAL `install()`
/// 同律（它直接写 `SYSCALLS[nr] = (h, class)`，同一号注册两次以后一次为准）。
/// 注册表号唯一律成立时首末同值；喂了带重复号的表，本面仍与派发表同判。
/// **未注册号 → [`SVC_CLASS_NONE`]**（空表亦然）。
pub const fn class_of_in(registry: &[(u8, u8)], nr: u8) -> u8 {
    let mut i = registry.len();
    while i > 0 {
        i -= 1;
        if registry[i].0 == nr {
            return registry[i].1;
        }
    }
    SVC_CLASS_NONE
}

/// 号→入口锁类：[`class_of_in`] 作用在 [`REGISTRY`] 上（在册项·boot 期注册
/// 语义纯投影）。**未注册号 → [`SVC_CLASS_NONE`]**——与 HAL `SYSCALLS` 默认槽
/// 全表 NONE 初始化同一律（未知/未实现/越界号零锁直达 `-ENOTSUP`，绝不
/// panic 绝不杀调用者）。
pub const fn class_of(nr: u8) -> u8 {
    class_of_in(REGISTRY, nr)
}

/// 分类完整性律的表参形：在册每一号的类恰是六类常量之一。位集拼错、带上两位
/// 状态位、单独取 REAPQ 的野类都算不完整——[`class_of_in`] 的值域由它兜底。
pub const fn classes_legal_in(registry: &[(u8, u8)]) -> bool {
    let mut i = 0;
    while i < registry.len() {
        let c = registry[i].1;
        let legal = c == SVC_CLASS_NONE
            || c == SVC_CLASS_TABLE
            || c == SVC_CLASS_SQ_RQ
            || c == SVC_CLASS_RQ_TABLE
            || c == SVC_CLASS_SQ_RQ_TABLE
            || c == SVC_CLASS_ALL;
        if !legal {
            return false;
        }
        i += 1;
    }
    true
}

/// 分类完整性律：[`classes_legal_in`] 作用在 [`REGISTRY`] 上。
pub const fn classes_legal() -> bool {
    classes_legal_in(REGISTRY)
}

/// NONE 实装号后继审计律（W3-Q100 修订——原「归零律」为 S-4 4-2 PT 锁
/// 落地前的保守面）：实装号落 NONE 须过 §A115 四问复审——①读者面数到
/// 底（copy 链 §A113 页表读者义务由 per-AS PT 锁同窗接管 = S-4 4-2 判
/// 例）；②共享面清点（KL 无剩余义务）；③锁序零新增边；④位感知判据
/// 不依赖被撤锁。在册 NONE 实装号 = [`NONE_DOWNGRADED_NRS`] 白名单
/// （逐号带判例注释），白名单外出现 NONE 项即违规。
pub const NONE_DOWNGRADED_NRS: &[u8] = &[0x61, 0x40, 0x87];

/// NONE 实装号恰等白名单律的表参形：`registry` 内 NONE 类号集 == `whitelist`
/// （多一号少一号都红——降档须带判例入册，防静默扩散）。拆成三条可单独注入的判据：
/// ① 白名单自身无重复号；② 白名单内每一号恰以 NONE 入册一次（没入册、入册两次
/// 都红）；③ 表内 NONE 号总数恰等白名单长度（多出的必是白名单外的 NONE 实装号）。
pub const fn none_class_audited_in(registry: &[(u8, u8)], whitelist: &[u8]) -> bool {
    // ① 白名单自身无重复号（有重复时「每号恰一次」会被同一行满足两次，③ 的
    //    计数守不住白名单外的 NONE 号）。
    let mut a = 0;
    while a < whitelist.len() {
        let mut b = a + 1;
        while b < whitelist.len() {
            if whitelist[a] == whitelist[b] {
                return false;
            }
            b += 1;
        }
        a += 1;
    }
    // ② 白名单内每一号恰以 NONE 入册一次。
    let mut k = 0;
    while k < whitelist.len() {
        let mut hits = 0;
        let mut i = 0;
        while i < registry.len() {
            if registry[i].1 == SVC_CLASS_NONE && registry[i].0 == whitelist[k] {
                hits += 1;
            }
            i += 1;
        }
        if hits != 1 {
            return false;
        }
        k += 1;
    }
    // ③ NONE 号总数恰等白名单长度。
    let mut none_cnt = 0;
    let mut i = 0;
    while i < registry.len() {
        if registry[i].1 == SVC_CLASS_NONE {
            none_cnt += 1;
        }
        i += 1;
    }
    none_cnt == whitelist.len()
}

/// NONE 实装号恰等白名单律：[`none_class_audited_in`] 作用在 [`REGISTRY`] 与
/// [`NONE_DOWNGRADED_NRS`] 上。
pub const fn none_class_audited() -> bool {
    none_class_audited_in(REGISTRY, NONE_DOWNGRADED_NRS)
}

/// 注册表号唯一律的表参形（无重复号——重复注册 = 后写覆盖前写，boot 期静默丢
/// handler 的编码错误面；install() 不查重，本面钉板执法）。
pub const fn nrs_unique_in(registry: &[(u8, u8)]) -> bool {
    let mut i = 0;
    while i < registry.len() {
        let mut j = i + 1;
        while j < registry.len() {
            if registry[i].0 == registry[j].0 {
                return false;
            }
            j += 1;
        }
        i += 1;
    }
    true
}

/// 注册表号唯一律：[`nrs_unique_in`] 作用在 [`REGISTRY`] 上。
pub const fn nrs_unique() -> bool {
    nrs_unique_in(REGISTRY)
}

// ============================================================================
// #62 Lock-Model Wave 2: Fine-Grained Syscall Lock Plan (v2)
// Dismantles global `KERN_LOCK` and eliminates O(N) all-CPU RQ pre-locking.
// ============================================================================

/// #62 v2 细粒度系统调用锁域分类：将原 v1 的粗粒度 `SVC_CLASS_*`（`KERN_LOCK` +
/// 全核 RQ 预锁）拆解为面向多核水平扩展的最小互斥域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FineLockDomain {
    /// 纯无锁 / 独立底层原语路径（如硬件时钟、原子快照、自带公平锁的 CPRNG、未实现桩）。
    Lockless,
    /// 仅持有目标地址空间的 per-AS 页表锁（`PT_LOCKS[asid % 1024]`），无全局大锁。
    PerAsPtOnly,
    /// 仅持有调用方进程级句柄表锁（伴随按需 `ALLOC_LOCK` 出帧），无全局大锁。
    PerProcessHandleTable,
    /// 仅持有每对象等待队列 / 通道锁，唤醒对端时按需定点锁目标核 RQ，零全核 RQ 预锁。
    PerObjectWait,
    /// 仅持有本核本地 runqueue 锁（如 `thread_yield` / `thread_sleep`），零跨核预锁。
    LocalCpuRqOnly,
    /// 按需定点锁单个目标核 RQ 或经 `TaskInhibitWord` 原子置位 + 定向 IPI 驱动。
    TargetedWakeRq,
    /// 全局生命周期与系统级单写者路径（进程/线程建灭、策略表发布、全局遥测、关机）。
    GlobalLifecycle,
}

/// #62 v2 单系统调用细粒度锁计划。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SvcLockPlanV2 {
    /// 系统调用号（与 `REGISTRY` 中的 ABI 号一一对应）。
    pub nr: u32,
    /// v2 细粒度锁域。
    pub domain: FineLockDomain,
    /// 是否仍需要获取全局 `KERN_LOCK`（仅 `GlobalLifecycle` 保留）。
    pub needs_global_kern_lock: bool,
    /// 是否需要在入口预锁全部 CPU 的 runqueue（v2 中恒为 `false`——彻底消灭 O(N) 全核预锁墙）。
    pub prelocks_all_rqs: bool,
}

const fn v2_plan(nr: u32, domain: FineLockDomain, needs_global_kern_lock: bool) -> SvcLockPlanV2 {
    SvcLockPlanV2 {
        nr,
        domain,
        needs_global_kern_lock,
        prelocks_all_rqs: false,
    }
}

/// #62 v2 全量细粒度系统调用锁计划注册表：与 v1 [`REGISTRY`] 逐号 1:1 对应，
/// 全部条目 `prelocks_all_rqs == false`（零全核 RQ 预锁），绝大多数高频路径迁移离 `KERN_LOCK`。
pub const REGISTRY_V2: &[SvcLockPlanV2] = &[
    // —— 句柄与等待/信号族（0x01..=0x06）——
    v2_plan(0x01, FineLockDomain::PerProcessHandleTable, false), // handle_close
    v2_plan(0x02, FineLockDomain::PerProcessHandleTable, false), // handle_duplicate
    v2_plan(0x03, FineLockDomain::PerProcessHandleTable, false), // handle_replace
    v2_plan(0x04, FineLockDomain::PerObjectWait, false),         // object_wait_one
    v2_plan(0x05, FineLockDomain::PerObjectWait, false),         // object_wait_many
    v2_plan(0x06, FineLockDomain::PerObjectWait, false),         // object_signal
    // —— 无锁时钟读（0x61）——
    v2_plan(0x61, FineLockDomain::Lockless, false), // clock_read
    // —— VMO 族（进程句柄表 + ALLOC_LOCK 出帧，脱离 KERN_LOCK）——
    v2_plan(0x11, FineLockDomain::PerProcessHandleTable, false), // vmo_create
    v2_plan(0x12, FineLockDomain::PerProcessHandleTable, false), // vmo_commit
    v2_plan(0x13, FineLockDomain::PerProcessHandleTable, false), // vmo_decommit
    v2_plan(0x14, FineLockDomain::PerProcessHandleTable, false), // vmo_read
    v2_plan(0x15, FineLockDomain::PerProcessHandleTable, false), // vmo_write
    v2_plan(0x1A, FineLockDomain::PerProcessHandleTable, false), // vmo_get_size
    v2_plan(0x1B, FineLockDomain::PerProcessHandleTable, false), // vmo_get_phys
    v2_plan(0x1C, FineLockDomain::PerProcessHandleTable, false), // vmo_cache_op
    // —— VMAR 族（仅本 AS 页表锁 PT_LOCKS，脱离 KERN_LOCK）——
    v2_plan(0x16, FineLockDomain::PerAsPtOnly, false), // vmar_map
    v2_plan(0x17, FineLockDomain::PerAsPtOnly, false), // vmar_unmap
    v2_plan(0x18, FineLockDomain::PerAsPtOnly, false), // vmar_protect
    v2_plan(0x19, FineLockDomain::PerAsPtOnly, false), // vmar_allocate
    // —— Pager 供给三号（每对象等待队列唤醒缺页者，零全核 RQ 预锁）——
    v2_plan(0x21, FineLockDomain::PerObjectWait, false), // pager_supply_pages
    v2_plan(0x23, FineLockDomain::PerObjectWait, false), // pager_supply_mapped
    v2_plan(0x24, FineLockDomain::PerObjectWait, false), // pager_supply_mapped_table
    // —— 生命周期、策略、电源与 CSPRNG 族 ——
    v2_plan(0x31, FineLockDomain::GlobalLifecycle, true),        // process_create
    v2_plan(0x32, FineLockDomain::TargetedWakeRq, false),        // process_start
    v2_plan(0x33, FineLockDomain::GlobalLifecycle, true),        // process_exit
    v2_plan(0x34, FineLockDomain::GlobalLifecycle, true),        // thread_create
    v2_plan(0x35, FineLockDomain::TargetedWakeRq, false),        // thread_start
    v2_plan(0x36, FineLockDomain::GlobalLifecycle, true),        // thread_exit
    v2_plan(0x37, FineLockDomain::LocalCpuRqOnly, false),        // thread_sleep
    v2_plan(0x63, FineLockDomain::LocalCpuRqOnly, false),        // timer_set（Wave 2CJ：纯睡眠面）
    v2_plan(0x3A, FineLockDomain::PerProcessHandleTable, false), // process_get_exit_code
    v2_plan(0x3B, FineLockDomain::GlobalLifecycle, true),        // process_terminate
    v2_plan(0x83, FineLockDomain::GlobalLifecycle, true),        // policy_bind
    v2_plan(0x88, FineLockDomain::GlobalLifecycle, true),        // power_off
    v2_plan(0x89, FineLockDomain::Lockless, false),              // cprng_draw（独立 CPRNG_LOCK）
    // —— 调度属性 / 挂起 / 让核 ——
    v2_plan(0x3C, FineLockDomain::TargetedWakeRq, false),        // sched_setattr
    v2_plan(0x3D, FineLockDomain::PerProcessHandleTable, false), // sched_getattr
    v2_plan(0x3E, FineLockDomain::TargetedWakeRq, false),        // process_suspend（TaskInhibitWord + 定向 IPI）
    v2_plan(0x3F, FineLockDomain::LocalCpuRqOnly, false),        // thread_yield
    // —— 遥测 / 黑匣子 / 开机事件 ——
    v2_plan(0x40, FineLockDomain::Lockless, false),              // sched_util_snapshot
    v2_plan(0x42, FineLockDomain::Lockless, false),              // cbox_drain
    v2_plan(0x43, FineLockDomain::PerProcessHandleTable, false), // boot_event
    v2_plan(0x44, FineLockDomain::PerProcessHandleTable, false), // process_pledge
    v2_plan(0x64, FineLockDomain::PerProcessHandleTable, false), // process_stats（CP-14 stats 查询面）
    v2_plan(0x65, FineLockDomain::PerProcessHandleTable, false), // power_cap_commit（CP-10 PM governor 写面）
    v2_plan(0x66, FineLockDomain::PerProcessHandleTable, false), // power_uclamp_commit（CP-10 PM governor 剩余件）
    // —— Channel / Event 族 ——
    v2_plan(0x51, FineLockDomain::PerProcessHandleTable, false), // channel_create
    v2_plan(0x52, FineLockDomain::PerObjectWait, false),         // channel_send
    v2_plan(0x53, FineLockDomain::PerObjectWait, false),         // channel_recv
    v2_plan(0x57, FineLockDomain::PerObjectWait, false),         // channel_recv_n
    v2_plan(0x54, FineLockDomain::PerProcessHandleTable, false), // event_create
    // —— 信号族 ——
    v2_plan(0x86, FineLockDomain::PerProcessHandleTable, false), // signal_send
    v2_plan(0x87, FineLockDomain::Lockless, false),              // signal_take
    // —— 未实现桩（恒返 -ENOTSUP，无内核共享状态）——
    v2_plan(0x4A, FineLockDomain::Lockless, false), // restricted_enter
    v2_plan(0x4B, FineLockDomain::Lockless, false), // restricted_kick
    v2_plan(0x77, FineLockDomain::Lockless, false), // guest_create
    v2_plan(0x78, FineLockDomain::Lockless, false), // vcpu_create
    v2_plan(0x79, FineLockDomain::Lockless, false), // vcpu_run
    // —— 全局遥测 ——
    v2_plan(0x84, FineLockDomain::GlobalLifecycle, true), // telemetry_open
];

/// 按系统调用号查询 v2 细粒度锁计划。
///
/// 未注册号返回 `Lockless`、无全局大锁、无全核 RQ 预锁。
pub const fn plan_of_v2(nr: u32) -> SvcLockPlanV2 {
    let mut i = 0;
    while i < REGISTRY_V2.len() {
        if REGISTRY_V2[i].nr == nr {
            return REGISTRY_V2[i];
        }
        i += 1;
    }
    SvcLockPlanV2 {
        nr,
        domain: FineLockDomain::Lockless,
        needs_global_kern_lock: false,
        prelocks_all_rqs: false,
    }
}

/// v2 系统调用结构锁窗出口清账判据：64 位 `HeldLockMask` 仅含纯结构锁位
/// （冻结 / 限流等状态位已拆至独立 `TaskInhibitWord`），无需掩去 `HELD_STATE_BITS`。
pub const fn svc_exit_clean_v2(held_mask: u64, declared_mask: u64) -> bool {
    held_mask == declared_mask
}

/// v2 退出钩子入口清账判据：`held_mask` 中允许存在的位仅限调用声明掩码 `svc_mask`
/// 与可选表锁位 `table_bit`，越界结构锁位即泄漏；不含任何 `HELD_STATE_BITS` 豁免。
pub const fn svc_hook_clean_v2(held_mask: u64, svc_mask: u64, table_bit: u64) -> bool {
    (held_mask & !svc_mask & !table_bit) == 0
}

/// 统计 v2 拆锁进度：返回 `(total_registered, zero_all_rq_prelock_count, lockless_or_fine_count)`。
pub const fn v2_dismantle_stats() -> (usize, usize, usize) {
    let total = REGISTRY_V2.len();
    let mut zero_all_rq_prelock_count = 0usize;
    let mut lockless_or_fine_count = 0usize;
    let mut i = 0usize;
    while i < REGISTRY_V2.len() {
        let p = REGISTRY_V2[i];
        if !p.prelocks_all_rqs {
            zero_all_rq_prelock_count += 1;
        }
        if !p.needs_global_kern_lock {
            lockless_or_fine_count += 1;
        }
        i += 1;
    }
    (total, zero_all_rq_prelock_count, lockless_or_fine_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 类位集六常量对 sched HELD_* 位值的组装律（kernel main.rs 六断言的
    /// host 可测形——位值漂移双执法面）。
    #[test]
    fn class_bits_mirror_held_assembly() {
        assert_eq!(SVC_CLASS_NONE, 0x00);
        assert_eq!(SVC_CLASS_TABLE, assembled_class(false, false, false, false, true));
        assert_eq!(
            SVC_CLASS_SQ_RQ,
            assembled_class(true, true, true, false, false)
        );
        assert_eq!(
            SVC_CLASS_RQ_TABLE,
            assembled_class(false, true, true, false, true)
        );
        assert_eq!(
            SVC_CLASS_SQ_RQ_TABLE,
            assembled_class(true, true, true, false, true)
        );
        assert_eq!(
            SVC_CLASS_ALL,
            assembled_class(true, true, true, true, true)
        );
        // 位值冻结锚：bit1=SQ / bit2=RQ0 / bit3=RQ1 / bit4=REAPQ / bit5=TABLE。
        assert_eq!(HELD_SQ_BIT, 0x02);
        assert_eq!(HELD_RQ0_BIT, 0x04);
        assert_eq!(HELD_RQ1_BIT, 0x08);
        assert_eq!(HELD_REAPQ_BIT, 0x10);
        assert_eq!(HELD_TABLE_BIT, 0x20);
        assert_eq!(SVC_CLASS_SQ_RQ_TABLE, 0x2E);
        assert_eq!(SVC_CLASS_SQ_RQ, 0x0E);
        assert_eq!(SVC_CLASS_RQ_TABLE, 0x2C);
        assert_eq!(SVC_CLASS_ALL, 0x3E);
    }

    /// REAPQ 位只在 ALL 出现：实装类无一单独取 REAPQ（kill/exit 链经全谱
    /// 包络——svc_enter 全量形同 ALL）。
    #[test]
    fn reapq_bit_only_in_all() {
        for &(nr, class) in REGISTRY {
            if class & HELD_REAPQ_BIT != 0 {
                assert_eq!(class, SVC_CLASS_ALL, "nr={nr:#04x} REAPQ 位须 ALL 档");
            }
        }
    }

    /// 表规模与形状：在册数钉在下面的断言里（手数——加号时有意识地改它）、无重复号。
    #[test]
    fn registry_shape() {
        assert_eq!(REGISTRY.len(), 59);
        assert!(nrs_unique());
    }

    /// NONE 实装号后继审计律（W3-Q100）：在册 NONE 号集恰等白名单
    /// 0x61/0x40/0x87（多一号少一号都红——§A115 四问复审是降档前置）。
    #[test]
    fn none_installed_class_audited() {
        assert!(none_class_audited());
    }

    /// 白名单外敌意注入对拍（负例）：白名单 ±一号（0x61 换 0x42）或表内
    /// 多一号 NONE，恰等律必红——执法面的执法面。
    #[test]
    fn none_audit_catches_drift() {
        // 结构性对拍：class_of 对三白名单号返 NONE、对非白名单实装号不返 NONE。
        for nr in NONE_DOWNGRADED_NRS {
            assert_eq!(class_of(*nr), SVC_CLASS_NONE, "nr={nr:#04x} 须 NONE");
        }
        for nr in [0x42u8, 0x84, 0x86, 0x88] {
            assert_ne!(class_of(nr), SVC_CLASS_NONE, "nr={nr:#04x} 不得 NONE");
        }
    }

    /// class_of 全表往返：注册号恰返在册类、未注册号一律 NONE。
    #[test]
    fn class_of_roundtrip_and_default() {
        for &(nr, class) in REGISTRY {
            assert_eq!(class_of(nr), class, "nr={nr:#04x} 往返失配");
        }
        // 未注册面：v1 预留 0x85 attest、调试槽退役位 0xFE/0xFF、随机空号
        //（0x61/0x40/0x87 W3-Q100 降档入册后移出此列——NONE 白名单）。
        for nr in [0x00u8, 0x07, 0x08, 0x10, 0x20, 0x25, 0x30, 0x38, 0x39,
            0x50, 0x55, 0x60, 0x62, 0x70, 0x80, 0x82, 0x85,
            0x8A, 0x90, 0xA0, 0xFE, 0xFF] {
            assert_eq!(class_of(nr), SVC_CLASS_NONE, "nr={nr:#04x} 须 NONE 默认");
        }
    }

    /// 敌意全域扫：0..=255 逐号 class_of 零 panic、值域 ⊆ {六类常量}。
    #[test]
    fn class_of_full_domain_bounded() {
        let legal = [
            SVC_CLASS_NONE,
            SVC_CLASS_TABLE,
            SVC_CLASS_SQ_RQ,
            SVC_CLASS_RQ_TABLE,
            SVC_CLASS_SQ_RQ_TABLE,
            SVC_CLASS_ALL,
        ];
        let mut none_cnt = 0;
        let mut hit_cnt = 0;
        for nr in 0u8..=255 {
            let c = class_of(nr);
            assert!(legal.contains(&c), "nr={nr:#04x} 越法定类域 {c:#04x}");
            if c == SVC_CLASS_NONE {
                none_cnt += 1;
            } else {
                hit_cnt += 1;
            }
        }
        // 命中的恰是「在册 − 白名单降档」号，其余全是 NONE（W3-Q100 后 NONE 面 =
        // 未注册号 + 白名单实装号；在册数变了这里不用改，下两行按表算）。
        let none_installed = (REGISTRY.len() - NONE_DOWNGRADED_NRS.len()) as u16;
        assert_eq!(hit_cnt, none_installed);
        assert_eq!(none_cnt, 256 - none_installed);
    }

    /// 落类面锚点抽查（§A113/§A115 判例形状）：W3-Q100 降档三平凡号
    /// 0x61/0x87/0x40 = NONE（PT 锁后继审计）；power_off/cprng_draw/
    /// policy_bind = TABLE；thread_sleep = SQ_RQ（无表无 KL）；
    /// vmo/vmar 一族 = TABLE（S-4 降档后）；create/exit/kill 一族 = ALL。
    #[test]
    fn anchor_classes() {
        assert_eq!(class_of(0x61), SVC_CLASS_NONE); // clock_read（W3-Q100）
        assert_eq!(class_of(0x87), SVC_CLASS_NONE); // signal_take（W3-Q100）
        assert_eq!(class_of(0x40), SVC_CLASS_NONE); // util_snapshot（W3-Q100）
        assert_eq!(class_of(0x88), SVC_CLASS_TABLE); // power_off
        assert_eq!(class_of(0x89), SVC_CLASS_TABLE); // cprng_draw
        assert_eq!(class_of(0x83), SVC_CLASS_TABLE); // policy_bind
        assert_eq!(class_of(0x37), SVC_CLASS_SQ_RQ); // thread_sleep
        for nr in [0x11u8, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x1B, 0x1C] {
            assert_eq!(class_of(nr), SVC_CLASS_TABLE, "vmo/vmar {nr:#04x}");
        }
        for nr in [0x31u8, 0x33, 0x34, 0x36, 0x3B, 0x51, 0x54] {
            assert_eq!(class_of(nr), SVC_CLASS_ALL, "create/exit/kill {nr:#04x}");
        }
        for nr in [0x32u8, 0x35] {
            assert_eq!(class_of(nr), SVC_CLASS_SQ_RQ_TABLE, "start {nr:#04x}");
        }
        assert_eq!(class_of(0x3F), SVC_CLASS_RQ_TABLE, "yield 0x3f");
        for nr in [0x01u8, 0x04, 0x05, 0x06, 0x21, 0x23, 0x24, 0x3E, 0x52, 0x53] {
            assert_eq!(class_of(nr), SVC_CLASS_SQ_RQ_TABLE, "wait/send/suspend {nr:#04x}");
        }
    }

    // ---- svc_exit_clean：结构锁窗出口清账律 ----

    #[test]
    fn svc_exit_clean_lock_bits_exact() {
        // 常态：锁位恰等于声明类（六类各一）。
        for c in [
            SVC_CLASS_NONE,
            SVC_CLASS_TABLE,
            SVC_CLASS_SQ_RQ,
            SVC_CLASS_RQ_TABLE,
            SVC_CLASS_SQ_RQ_TABLE,
            SVC_CLASS_ALL,
        ] {
            assert!(svc_exit_clean(c, c), "class {c:#x}");
        }
        // 锁位照旧执法：多一位（越类持有/泄漏）、少一位（提前放锁）都不过。
        assert!(
            !svc_exit_clean(SVC_CLASS_SQ_RQ_TABLE | HELD_REAPQ_BIT, SVC_CLASS_SQ_RQ_TABLE),
            "越类持有 REAPQ"
        );
        assert!(
            !svc_exit_clean(SVC_CLASS_SQ_RQ_TABLE & !HELD_TABLE_BIT, SVC_CLASS_SQ_RQ_TABLE),
            "表位提前放掉"
        );
        assert!(!svc_exit_clean(HELD_SQ_BIT, SVC_CLASS_NONE), "NONE 类漏一把 SQ");
        assert!(
            !svc_exit_clean(SVC_CLASS_ALL, SVC_CLASS_TABLE),
            "声明只取表、手上却是全谱"
        );
        // bit0 不是状态位：照样按锁位记账（掩码只放 0xC0 两位）。
        assert!(!svc_exit_clean(0x01, SVC_CLASS_NONE));
    }

    #[test]
    fn svc_exit_clean_state_bits_exempt() {
        // 2026-12-05 二十轮门第 18 轮实抓的那一枚：0x2E 类调用的出口
        // held=0xAE——多出的 0x80 是限流位，不是锁。
        assert_eq!(0xAEu8, SVC_CLASS_SQ_RQ_TABLE | 0x80);
        assert!(svc_exit_clean(0xAE, SVC_CLASS_SQ_RQ_TABLE));
        // 冻结、限流两位单独或一起来，对任一声明类都不算账。
        for st in [0x40u8, 0x80, HELD_STATE_BITS] {
            for c in [
                SVC_CLASS_NONE,
                SVC_CLASS_TABLE,
                SVC_CLASS_SQ_RQ,
                SVC_CLASS_RQ_TABLE,
                SVC_CLASS_SQ_RQ_TABLE,
                SVC_CLASS_ALL,
            ] {
                assert!(svc_exit_clean(c | st, c), "state {st:#x} class {c:#x}");
            }
        }
        // 状态位不替锁位挡账：掩掉状态位之后多出的锁位照样红。
        assert!(!svc_exit_clean(0xAE | HELD_REAPQ_BIT, SVC_CLASS_SQ_RQ_TABLE));
        assert!(!svc_exit_clean(HELD_STATE_BITS | HELD_SQ_BIT, SVC_CLASS_NONE));
        // 掩码恰是两位：bit0 到 bit5 不在其中。
        assert_eq!(HELD_STATE_BITS, 0xC0);
        assert_eq!(HELD_STATE_BITS & !0xC0, 0);
        // 声明类不得含状态位：含了永不清账（注册表里没有这种类，钉住不让它进来）。
        assert!(!svc_exit_clean(HELD_STATE_BITS, HELD_STATE_BITS));
        assert!(!svc_exit_clean(0xFF, SVC_CLASS_ALL | 0x80));
    }

    #[test]
    fn svc_hook_clean_lock_bits_within_mask() {
        // 常态：锁位恰为声明类（六类各一），或少于声明类（提前放掉的不算越类）。
        for c in [
            SVC_CLASS_NONE,
            SVC_CLASS_TABLE,
            SVC_CLASS_SQ_RQ,
            SVC_CLASS_RQ_TABLE,
            SVC_CLASS_SQ_RQ_TABLE,
            SVC_CLASS_ALL,
        ] {
            assert!(svc_hook_clean(c, c), "class {c:#x}");
            assert!(svc_hook_clean(c & !HELD_SQ_BIT, c), "class {c:#x} 少一把 SQ");
            // 表锁位随调用语境可置：不诊。
            assert!(svc_hook_clean(c | HELD_TABLE_BIT, c), "class {c:#x} 带表位");
        }
        assert!(svc_hook_clean(HELD_TABLE_BIT, SVC_CLASS_NONE));
        // 越类的结构位是泄漏：不过。
        assert!(
            !svc_hook_clean(SVC_CLASS_SQ_RQ_TABLE | HELD_REAPQ_BIT, SVC_CLASS_SQ_RQ_TABLE),
            "越类持有 REAPQ"
        );
        assert!(
            !svc_hook_clean(HELD_SQ_BIT, SVC_CLASS_NONE),
            "内核任务直调面无声明，带结构位即泄漏"
        );
        assert!(
            !svc_hook_clean(SVC_CLASS_ALL, SVC_CLASS_TABLE),
            "声明只取表、手上却是全谱"
        );
        // bit0 不是状态位：照样按锁位记账。
        assert!(!svc_hook_clean(0x01, SVC_CLASS_NONE));
    }

    #[test]
    fn svc_hook_clean_state_bits_exempt() {
        // 在 EL0 被限位的任务转头调 process_exit：全谱死亡路径带着限流位进钩子。
        assert_eq!(0xBEu8, SVC_CLASS_ALL | 0x80);
        assert!(svc_hook_clean(0xBE, SVC_CLASS_ALL));
        // 冻结、限流两位对任一声明类都不算账；带表位、或窗外（内核任务直调
        // 面）带着走也不算。
        for st in [0x40u8, 0x80, HELD_STATE_BITS] {
            for c in [
                SVC_CLASS_NONE,
                SVC_CLASS_TABLE,
                SVC_CLASS_SQ_RQ,
                SVC_CLASS_RQ_TABLE,
                SVC_CLASS_SQ_RQ_TABLE,
                SVC_CLASS_ALL,
            ] {
                assert!(svc_hook_clean(c | st, c), "state {st:#x} class {c:#x}");
                assert!(
                    svc_hook_clean(c | st | HELD_TABLE_BIT, c),
                    "state {st:#x} class {c:#x} 带表位"
                );
            }
            assert!(svc_hook_clean(st, SVC_CLASS_NONE), "state {st:#x} 窗外");
        }
        // 状态位不替锁位挡账：掩掉状态位之后越类的锁位照样红。
        // 越类的锁位：声明类是不含 REAPQ 的 0x2E，手上却带着 REAPQ（全谱类本身就含
        // REAPQ，拿它当声明类造不出越类）。
        assert!(!svc_hook_clean(SVC_CLASS_SQ_RQ_TABLE | 0x80 | HELD_REAPQ_BIT, SVC_CLASS_SQ_RQ_TABLE));
        assert!(
            !svc_hook_clean(SVC_CLASS_TABLE | HELD_STATE_BITS | HELD_SQ_BIT, SVC_CLASS_TABLE),
            "SQ 不在声明类里"
        );
        assert!(!svc_hook_clean(HELD_STATE_BITS | HELD_SQ_BIT, SVC_CLASS_NONE));
    }

    // ---- 分类完整性与无遗漏不变量（sched-lock 车道，急单 URG-20261207-052525-2929f2）----

    /// 无遗漏律的执法面：`REGISTRY` 与内核 `install()` 的 `reg()` 表逐行对应——直接读内核
    /// 源码（号来自 `abi_gen.rs` 的 `NR_*` 常量或字面量，类是 `SVC_CLASS_*` 常量名），两张
    /// `(号, 类)` 表排序后逐项相等。此前这条只靠纪律：两张表各写一遍，漏一行、多一行、
    /// 错一类，宿主测试照样绿——而内核里新装一个号却没在这里入册，它在宿主钉板上的
    /// 落类就是默认档 NONE。
    #[test]
    fn registry_mirrors_kernel_install_no_omission() {
        const KERNEL_SYSCALL_RS: &str = include_str!("../../kernel/src/syscall.rs");
        const KERNEL_ABI_GEN_RS: &str = include_str!("../../kernel/src/abi_gen.rs");
        const CLASSES: [(&str, u8); 6] = [
            ("SVC_CLASS_NONE", SVC_CLASS_NONE),
            ("SVC_CLASS_TABLE", SVC_CLASS_TABLE),
            ("SVC_CLASS_SQ_RQ", SVC_CLASS_SQ_RQ),
            ("SVC_CLASS_RQ_TABLE", SVC_CLASS_RQ_TABLE),
            ("SVC_CLASS_SQ_RQ_TABLE", SVC_CLASS_SQ_RQ_TABLE),
            ("SVC_CLASS_ALL", SVC_CLASS_ALL),
        ];
        fn parse_int(text: &str) -> Option<u8> {
            let t = text.trim();
            match t.strip_prefix("0x") {
                Some(hex) => u8::from_str_radix(hex, 16).ok(),
                None => t.parse::<u8>().ok(),
            }
        }

        // `abi_gen.rs`：`pub const NR_X: usize = 0x..;`
        let mut nr_of: Vec<(&str, u8)> = Vec::new();
        for line in KERNEL_ABI_GEN_RS.lines() {
            let t = line.trim();
            if !t.starts_with("pub const NR_") {
                continue;
            }
            let (name, rest) = t["pub const ".len()..]
                .split_once(':')
                .expect("NR_ 常量行须带类型");
            let value = rest
                .split('=')
                .nth(1)
                .and_then(|v| v.trim().strip_suffix(';'))
                .expect("NR_ 常量须有值");
            let v = parse_int(value)
                .unwrap_or_else(|| panic!("NR_ 常量 {name} 的值 {value} 不是 u8 字面量"));
            nr_of.push((name.trim(), v));
        }
        assert!(nr_of.len() >= 40, "abi_gen.rs 的 NR_ 常量只解析出 {} 个", nr_of.len());

        // `install()` 函数体：从函数头到第一行顶格 `}` 之间。
        let lines: Vec<&str> = KERNEL_SYSCALL_RS.lines().collect();
        let start = lines
            .iter()
            .position(|l| l.starts_with("pub fn install()"))
            .expect("内核须有 install()");
        let end = (start + 1..lines.len())
            .find(|&i| lines[i] == "}")
            .expect("install() 须有顶格的收尾花括号");

        // 全文件的每一行 `reg(号, handler, SVC_CLASS_X);` 都须落在 install() 里。
        let mut kernel: Vec<(u8, u8)> = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let t = line.trim();
            if !t.starts_with("reg(") || !t.ends_with(");") {
                continue;
            }
            assert!(
                start < i && i < end,
                "install() 之外还有一行注册：第 {} 行 {t}",
                i + 1
            );
            let args: Vec<&str> = t["reg(".len()..t.len() - 2]
                .split(',')
                .map(str::trim)
                .collect();
            assert_eq!(args.len(), 3, "reg() 行须恰三参：{t}");
            let nr = match parse_int(args[0]) {
                Some(v) => v,
                None => nr_of
                    .iter()
                    .find(|(n, _)| *n == args[0])
                    .map(|(_, v)| *v)
                    .unwrap_or_else(|| {
                        panic!("reg() 的号 {} 既不是字面量也不是 abi_gen 的 NR_ 常量", args[0])
                    }),
            };
            let class = CLASSES
                .iter()
                .find(|(n, _)| *n == args[2])
                .map(|(_, v)| *v)
                .unwrap_or_else(|| panic!("reg() 的类 {} 不是六类常量之一", args[2]));
            kernel.push((nr, class));
        }
        // 解析本身不许空转：内核源码里的 `reg()` 一行不少地读到了——钉的行数是手数，
        // 与注册表在册数是同一个数。
        // 对不上时把差集一并印出来（install_mismatch_report）：先知道差在哪个号，
        // 还是根本不差号、只是这一行的字面量没跟着改。
        assert_eq!(
            kernel.len(),
            59,
            "{}",
            install_mismatch_report(&kernel, REGISTRY)
        );
        assert!(nrs_unique_in(&kernel), "内核 install() 自己不得重复注册同一个号");

        let mut registry: Vec<(u8, u8)> = REGISTRY.to_vec();
        kernel.sort_unstable();
        registry.sort_unstable();
        // 分开报：漏（内核有、注册表无）、多（注册表有、内核无）、错（同号异类）。
        for k in &kernel {
            assert!(
                registry.iter().any(|r| r.0 == k.0),
                "漏：内核装了 {:#04x}（类 {:#04x}），注册表没有",
                k.0,
                k.1
            );
        }
        for r in &registry {
            assert!(
                kernel.iter().any(|k| k.0 == r.0),
                "多：注册表有 {:#04x}（类 {:#04x}），内核没装",
                r.0,
                r.1
            );
        }
        for k in &kernel {
            let r = registry.iter().find(|r| r.0 == k.0).unwrap();
            assert_eq!(k.1, r.1, "错：{:#04x} 内核落 {:#04x}、注册表落 {:#04x}", k.0, k.1, r.1);
        }
        assert_eq!(kernel.len(), registry.len());
        // v2 同查（不靠「内核 ↔ v1」「v1 ↔ v2」两段传递）：内核装的每个号都有 v2 锁计划。
        // 漏了的话 plan_of_v2 给的是 Lockless 兜底——一个实装号零锁直达。
        // 兜底计划也带着调用方给的号（plan_of_v2 对未注册号回 `nr` 原值），所以「往返」
        // 证明不了在册——必须直接在 REGISTRY_V2 里找到这个号的条目。
        for &(nr, _) in &kernel {
            let entry = REGISTRY_V2
                .iter()
                .find(|p| p.nr == nr as u32)
                .unwrap_or_else(|| panic!("内核装了 {nr:#04x}，REGISTRY_V2 里没有它的锁计划"));
            assert_eq!(plan_of_v2(nr as u32), *entry, "nr={nr:#04x} 计划往返");
        }
        assert_eq!(REGISTRY_V2.len(), kernel.len(), "v2 计划数须等内核装的号数");
    }

    /// `install()` 对拍在行数对不上时的诊断串。只报「left: 59 right: 58」时，作者还得
    /// 自己去找差在哪个号、或者根本不差号——火车 12-09 22:43、23:12 两趟门就红在这里：
    /// 一张票并基后五处字面量改了四处，两边号集合其实相同。差在哪就点名到号：
    /// - 内核有而注册表没有（漏）、注册表有而内核没装（多），各按号序；
    /// - 内核把同一个号注册了多次——两边号集合相同与否都报；
    /// - 都没有：两边号集合相同，只是钉行数的字面量没跟着改。
    /// 前两样同时有就两句都说——只报其一，作者得改一轮才知道还有第二样。
    ///
    /// 钉的那个数由断言自己印（left / right），这里不再抄一遍——同一条语句里
    /// 两处手数会再漂一次。
    fn install_mismatch_report(kernel: &[(u8, u8)], registry: &[(u8, u8)]) -> String {
        let nrs = |table: &[(u8, u8)]| table.iter().map(|&(nr, _)| nr).collect::<Vec<u8>>();
        let kernel_nrs = nrs(kernel);
        let registry_nrs = nrs(registry);
        let mut missing: Vec<u8> = kernel_nrs
            .iter()
            .copied()
            .filter(|n| !registry_nrs.contains(n))
            .collect();
        let mut extra: Vec<u8> = registry_nrs
            .iter()
            .copied()
            .filter(|n| !kernel_nrs.contains(n))
            .collect();
        let mut dups: Vec<u8> = kernel_nrs
            .iter()
            .copied()
            .filter(|n| kernel_nrs.iter().filter(|m| *m == n).count() > 1)
            .collect();
        for v in [&mut missing, &mut extra, &mut dups] {
            v.sort_unstable();
            v.dedup();
        }
        let list = |v: &[u8]| {
            if v.is_empty() {
                "无".to_string()
            } else {
                v.iter()
                    .map(|n| format!("{n:#04x}"))
                    .collect::<Vec<_>>()
                    .join("、")
            }
        };
        let sets_differ = !missing.is_empty() || !extra.is_empty();
        // 集合相同时先点明「行数差在重复号上」；集合不同时前一句已经说了差在哪。
        let dup_lead = match sets_differ {
            true => "",
            false => "两边号集合相同，但",
        };
        let mut found: Vec<String> = Vec::new();
        if sets_differ {
            found.push(format!(
                "内核有而注册表没有：{}；注册表有而内核没装：{}",
                list(&missing),
                list(&extra)
            ));
        }
        if !dups.is_empty() {
            found.push(format!(
                "{dup_lead}内核把同一个号注册了多次：{}",
                list(&dups)
            ));
        }
        if found.is_empty() {
            found.push("两边号集合相同——只是钉行数的字面量没跟着改".to_string());
        }
        format!(
            "内核 install() 的 reg() 行数与这里钉的对不上：内核 {} 行；{}。同步改本测试与注册表",
            kernel.len(),
            found.join("；")
        )
    }

    /// 诊断串自己的钉板：每种情形各说各的话，号印两位十六进制、按号序点名，空的差集写「无」。
    #[test]
    fn install_mismatch_report_names_the_difference() {
        let reg: [(u8, u8); 3] = [
            (0x01, SVC_CLASS_TABLE),
            (0x02, SVC_CLASS_TABLE),
            (0x44, SVC_CLASS_TABLE),
        ];
        // 头尾两句各情形都一样，钉的是「内核 N 行；〔诊断〕。同步改本测试与注册表」这个壳，
        // 行数按喂进去的表算、不手数；中间的〔诊断〕取出来整段逐字比——多一句、少一句、
        // 换个说法都红，不看「包含」。
        let said = |kernel: &[(u8, u8)], registry: &[(u8, u8)]| {
            let r = install_mismatch_report(kernel, registry);
            let head = format!(
                "内核 install() 的 reg() 行数与这里钉的对不上：内核 {} 行；",
                kernel.len()
            );
            let why = r
                .strip_prefix(&head)
                .unwrap_or_else(|| panic!("诊断串开头不对：{r}"));
            why.strip_suffix("。同步改本测试与注册表")
                .unwrap_or_else(|| panic!("诊断串结尾不对：{r}"))
                .to_string()
        };
        // 两边号集合相同：只是钉行数的字面量没跟着改。
        assert_eq!(
            said(&reg, &reg),
            "两边号集合相同——只是钉行数的字面量没跟着改"
        );
        // 漏：内核多装一个号。
        let mut k = reg.to_vec();
        k.push((0x4A, SVC_CLASS_TABLE));
        assert_eq!(
            said(&k, &reg),
            "内核有而注册表没有：0x4a；注册表有而内核没装：无"
        );
        // 多：注册表多一行。
        assert_eq!(
            said(&reg[..2], &reg),
            "内核有而注册表没有：无；注册表有而内核没装：0x44"
        );
        // 两头都差：分开列，各按号序。
        let both: [(u8, u8); 4] = [
            (0x01, SVC_CLASS_TABLE),
            (0x02, SVC_CLASS_TABLE),
            (0x9A, SVC_CLASS_TABLE),
            (0x45, SVC_CLASS_TABLE),
        ];
        assert_eq!(
            said(&both, &reg),
            "内核有而注册表没有：0x45、0x9a；注册表有而内核没装：0x44"
        );
        // 内核把同一个号注册了三次：集合相同、行数多；重复号只点一次。
        let mut k = reg.to_vec();
        k.push((0x02, SVC_CLASS_TABLE));
        k.push((0x02, SVC_CLASS_TABLE));
        assert_eq!(
            said(&k, &reg),
            "两边号集合相同，但内核把同一个号注册了多次：0x02"
        );
        // 恰注册两次也是重复——不是「只差一次」才算。
        let mut k = reg.to_vec();
        k.push((0x02, SVC_CLASS_TABLE));
        assert_eq!(
            said(&k, &reg),
            "两边号集合相同，但内核把同一个号注册了多次：0x02"
        );
        // 两头都差、内核还重复注册：两句都说，先漏 / 多、后重复号；这里不再说「集合相同」。
        let mut k = reg.to_vec();
        k.push((0x9A, SVC_CLASS_TABLE));
        k.push((0x02, SVC_CLASS_TABLE));
        assert_eq!(
            said(&k, &reg[..2]),
            "内核有而注册表没有：0x44、0x9a；注册表有而内核没装：无；内核把同一个号注册了多次：0x02"
        );
    }

    /// 细粒度分类的分布：六档全有在册号；各档的数钉在下面的断言里（手数，与内核
    /// `install()` 两面对过），六档之和须等于在册数。
    #[test]
    fn class_distribution_matches_hand_count() {
        let count = |class: u8| REGISTRY.iter().filter(|&&(_, c)| c == class).count();
        assert_eq!(count(SVC_CLASS_TABLE), 30);
        assert_eq!(count(SVC_CLASS_SQ_RQ_TABLE), 16);
        assert_eq!(count(SVC_CLASS_ALL), 7);
        assert_eq!(count(SVC_CLASS_NONE), 3);
        assert_eq!(count(SVC_CLASS_SQ_RQ), 2);
        assert_eq!(count(SVC_CLASS_RQ_TABLE), 1);
        assert_eq!(REGISTRY.len(), 30 + 16 + 7 + 3 + 2 + 1);
        assert!(classes_legal());
        assert!(nrs_unique());
        assert!(none_class_audited());
    }

    /// 分类完整性律（`classes_legal_in`）的敌意面：全值域 256 个类值里恰六个合法；
    /// 野类只要出现一行（在首、在尾、在中间、独占一表）都判不完整。
    #[test]
    fn classes_legal_law_full_domain_and_adversarial() {
        const SIX: [u8; 6] = [
            SVC_CLASS_NONE,
            SVC_CLASS_TABLE,
            SVC_CLASS_SQ_RQ,
            SVC_CLASS_RQ_TABLE,
            SVC_CLASS_SQ_RQ_TABLE,
            SVC_CLASS_ALL,
        ];
        assert!(classes_legal_in(&[]), "空表平凡完整");
        for c in SIX {
            assert!(classes_legal_in(&[(0x00, c), (0x01, c)]), "六类常量合法：{c:#04x}");
        }
        for v in 0..=255u8 {
            assert_eq!(
                classes_legal_in(&[(0x12, v)]),
                SIX.contains(&v),
                "类值 {v:#04x}"
            );
        }
        // 具名野类：拼错一位、带上退役的 bit0、单独取 REAPQ、带两位状态位。
        for bad in [
            0x01u8, 0x02, 0x04, 0x08, 0x10, 0x21, 0x22, 0x38, 0x3F, 0x2E | 0x40, 0x2E | 0x80,
            0x3E | HELD_STATE_BITS, 0xC0, 0xFF,
        ] {
            assert!(
                !classes_legal_in(&[(0x11, SVC_CLASS_TABLE), (0x12, bad), (0x13, SVC_CLASS_ALL)]),
                "野类 {bad:#04x} 夹在中间须判不完整"
            );
            assert!(
                !classes_legal_in(&[(0x12, bad), (0x11, SVC_CLASS_TABLE)]),
                "野类 {bad:#04x} 在首行须判不完整"
            );
            assert!(
                !classes_legal_in(&[(0x11, SVC_CLASS_TABLE), (0x12, bad)]),
                "野类 {bad:#04x} 在尾行须判不完整"
            );
            assert!(
                !classes_legal_in(&[(0x12, bad)]),
                "野类 {bad:#04x} 独占一表须判不完整"
            );
        }
    }

    /// `class_of_in` 与 HAL `install()` 同律：后写覆盖前写；未注册与空表都落 NONE。
    /// 在册的 NONE 与未注册的 NONE 在 `class_of` 上同值——把两者分开的是
    /// `nrs_unique` 与 `none_class_audited` 两条律，不是 `class_of`。
    #[test]
    fn class_of_in_mirrors_install_last_write_wins() {
        assert_eq!(class_of_in(&[], 0x01), SVC_CLASS_NONE);
        assert_eq!(class_of_in(&[(0x01, SVC_CLASS_TABLE)], 0x02), SVC_CLASS_NONE);
        let dup = [
            (0x07, SVC_CLASS_TABLE),
            (0x08, SVC_CLASS_NONE),
            (0x07, SVC_CLASS_SQ_RQ),
        ];
        assert_eq!(class_of_in(&dup, 0x07), SVC_CLASS_SQ_RQ, "后写覆盖前写");
        let mut dup_rev = dup;
        dup_rev.swap(0, 2);
        assert_eq!(class_of_in(&dup_rev, 0x07), SVC_CLASS_TABLE, "换一行写也一样");
        assert_eq!(class_of_in(&dup, 0x08), SVC_CLASS_NONE, "在册的 NONE");
        assert_eq!(class_of_in(&dup, 0x09), SVC_CLASS_NONE, "未注册也是 NONE——同值");
        assert!(!nrs_unique_in(&dup), "带重复号的表不过唯一律");
        for nr in 0..=255u8 {
            assert_eq!(class_of(nr), class_of_in(REGISTRY, nr), "nr={nr:#04x}");
        }
    }

    /// NONE 审计律（`none_class_audited_in`）的敌意面：三条判据各自单独注坏。
    #[test]
    fn none_audit_law_adversarial() {
        const N: u8 = SVC_CLASS_NONE;
        let wl = [0x61u8, 0x40, 0x87];
        let good = [
            (0x61, N),
            (0x11, SVC_CLASS_TABLE),
            (0x40, N),
            (0x87, N),
            (0x37, SVC_CLASS_SQ_RQ),
        ];
        assert!(none_class_audited_in(&good, &wl));
        assert!(none_class_audited_in(&[(0x87, N), (0x40, N), (0x61, N)], &wl), "与行序无关");

        // ③ 白名单外多一个 NONE 实装号。
        let mut extra = good.to_vec();
        extra.push((0x42, N));
        assert!(!none_class_audited_in(&extra, &wl), "白名单外的 NONE 号须红");
        let mut extra_front = vec![(0x42, N)];
        extra_front.extend_from_slice(&good);
        assert!(!none_class_audited_in(&extra_front, &wl));

        // ② 白名单里的号没入册 / 入册了却没落 NONE / 以 NONE 入册两次。
        assert!(!none_class_audited_in(&[(0x61, N), (0x40, N)], &wl), "0x87 缺");
        assert!(!none_class_audited_in(&good, &[0x61, 0x40, 0x87, 0x99]), "白名单多一个没入册的号");
        assert!(
            !none_class_audited_in(
                &[(0x61, N), (0x11, SVC_CLASS_TABLE), (0x40, N), (0x87, SVC_CLASS_TABLE)],
                &wl
            ),
            "0x87 在册却落 TABLE"
        );
        assert!(
            !none_class_audited_in(&[(0x61, N), (0x61, N), (0x40, N), (0x87, N)], &wl),
            "0x61 以 NONE 入册两次"
        );
        // ② 必须是独立判据：总数对得上、号却不对（一个号顶了另一个号的名额）——
        // 只查总数与白名单查重的实现会放过这两张表。
        assert!(
            !none_class_audited_in(&[(0x61, N), (0x61, N), (0x40, N)], &wl),
            "0x61 顶了 0x87 的名额：总数对、号不对"
        );
        assert!(
            !none_class_audited_in(
                &[(0x61, N), (0x40, N), (0x11, SVC_CLASS_TABLE), (0x40, N)],
                &wl
            ),
            "0x40 顶了 0x87 的名额：总数对、号不对"
        );

        // 空表配非空白名单：③ 计数不等。
        assert!(!none_class_audited_in(&[], &wl));

        // ① 白名单自身重复：配上白名单外的 NONE 号凑够计数也红。
        let dup_wl = [0x61u8, 0x61, 0x40, 0x87];
        assert!(!none_class_audited_in(
            &[(0x61, N), (0x40, N), (0x87, N), (0x99, N)],
            &dup_wl
        ));
        assert!(!none_class_audited_in(&good, &dup_wl));

        // 空白名单：表里一个 NONE 都不许有；空表空白名单平凡成立。
        assert!(none_class_audited_in(&[(0x11, SVC_CLASS_TABLE)], &[]));
        assert!(!none_class_audited_in(&[(0x11, SVC_CLASS_TABLE), (0x61, N)], &[]));
        assert!(none_class_audited_in(&[], &[]));
    }

    /// 号唯一律（`nrs_unique_in`）的敌意面：重复出现在头部、相邻、尾部、隔着别的号，
    /// 落类相同或不同都算重复。
    #[test]
    fn nrs_unique_law_adversarial() {
        assert!(nrs_unique_in(&[]));
        assert!(nrs_unique_in(&[(0x01, SVC_CLASS_TABLE)]));
        assert!(nrs_unique_in(&[(0x01, SVC_CLASS_TABLE), (0x02, SVC_CLASS_TABLE)]));
        for (i, j) in [(0usize, 1usize), (1, 2), (0, 3), (2, 3)] {
            let mut t = vec![
                (0x01u8, SVC_CLASS_TABLE),
                (0x02, SVC_CLASS_SQ_RQ),
                (0x03, SVC_CLASS_NONE),
                (0x04, SVC_CLASS_ALL),
            ];
            t[j].0 = t[i].0;
            assert!(!nrs_unique_in(&t), "第 {i}、{j} 行同号须判重复");
        }
    }

    /// 清账两律的全域逐位对拍：`held_locks` 256 个值 × 六类声明 = 1536 格。期望值不取
    /// 两律自己的整字节掩码写法，改按位逐个判：出口律 ⇔ 低六位恰等声明类；钩子律 ⇔
    /// bit0..bit4 里凡置位的都在声明类内（表位 bit5 不诊）。两位状态位对两律都不算账。
    /// 顺带钉包含关系：出口清账 ⇒ 钩子干净；每类恰 4 种清账组合（状态位的四种）。
    #[test]
    fn exit_and_hook_clean_bitwise_oracle_over_full_domain() {
        let classes = [
            SVC_CLASS_NONE,
            SVC_CLASS_TABLE,
            SVC_CLASS_SQ_RQ,
            SVC_CLASS_RQ_TABLE,
            SVC_CLASS_SQ_RQ_TABLE,
            SVC_CLASS_ALL,
        ];
        assert_eq!(HELD_STATE_BITS, 0xC0, "状态位恰是 bit6、bit7——逐位 oracle 的前提");
        let mut clean_pairs = 0usize;
        for held in 0..=255u8 {
            for &c in &classes {
                let mut low_six = 0u8;
                let mut hook_expect = true;
                for b in 0..6u32 {
                    let bit = 1u8 << b;
                    if held & bit != 0 {
                        low_six |= bit;
                        if b != 5 && c & bit == 0 {
                            hook_expect = false;
                        }
                    }
                }
                let exit_expect = low_six == c;
                assert_eq!(
                    svc_exit_clean(held, c),
                    exit_expect,
                    "出口律 held={held:#04x} class={c:#04x}"
                );
                assert_eq!(
                    svc_hook_clean(held, c),
                    hook_expect,
                    "钩子律 held={held:#04x} class={c:#04x}"
                );
                if exit_expect {
                    clean_pairs += 1;
                    assert!(hook_expect, "出口清账 ⇒ 钩子干净：held={held:#04x} class={c:#04x}");
                }
            }
        }
        assert_eq!(clean_pairs, 6 * 4);
    }

    // ---- #62 Lock-Model Wave 2: SvcLockPlanV2 & 64-bit clean laws ----

    /// v1 `REGISTRY` 与 v2 `REGISTRY_V2` 严格 1:1 号覆盖、无重复号、往返一致。
    #[test]
    fn v2_registry_exact_parity_with_v1() {
        assert_eq!(REGISTRY_V2.len(), REGISTRY.len());
        // REGISTRY_V2 内部无重复号
        for i in 0..REGISTRY_V2.len() {
            for j in (i + 1)..REGISTRY_V2.len() {
                assert_ne!(
                    REGISTRY_V2[i].nr, REGISTRY_V2[j].nr,
                    "REGISTRY_V2 出现重复号 {:#04x}",
                    REGISTRY_V2[i].nr
                );
            }
        }
        // v1 -> v2 覆盖 + plan_of_v2 往返
        for &(nr, _) in REGISTRY {
            let nr32 = nr as u32;
            let entry = REGISTRY_V2.iter().find(|p| p.nr == nr32);
            assert!(entry.is_some(), "v1 号 {nr:#04x} 缺失于 REGISTRY_V2");
            assert_eq!(plan_of_v2(nr32), *entry.unwrap());
        }
        // v2 -> v1 反向覆盖（双向严格 1:1）
        for p in REGISTRY_V2 {
            assert!(p.nr <= u8::MAX as u32, "v2 号 {:#x} 越 u8 域", p.nr);
            assert!(
                REGISTRY.iter().any(|&(nr, _)| nr as u32 == p.nr),
                "v2 多余号 {:#04x} 不在 v1 REGISTRY",
                p.nr
            );
        }
    }

    /// 零全核 RQ 预锁律与拆锁统计一致性：全部在册号 `prelocks_all_rqs == false`，
    /// 且仅 `GlobalLifecycle` 保留 `needs_global_kern_lock == true`。
    #[test]
    fn v2_zero_all_rq_prelock_and_dismantle_stats() {
        let mut saw_lockless = false;
        let mut saw_pt = false;
        let mut saw_ht = false;
        let mut saw_obj = false;
        let mut saw_local_rq = false;
        let mut saw_target_rq = false;
        let mut saw_global = false;

        for p in REGISTRY_V2 {
            assert!(
                !p.prelocks_all_rqs,
                "nr={:#04x} 不得预锁全核 RQ",
                p.nr
            );
            assert_eq!(
                p.needs_global_kern_lock,
                matches!(p.domain, FineLockDomain::GlobalLifecycle),
                "nr={:#04x} GlobalLifecycle 与 needs_global_kern_lock 须严格一致",
                p.nr
            );
            match p.domain {
                FineLockDomain::Lockless => saw_lockless = true,
                FineLockDomain::PerAsPtOnly => saw_pt = true,
                FineLockDomain::PerProcessHandleTable => saw_ht = true,
                FineLockDomain::PerObjectWait => saw_obj = true,
                FineLockDomain::LocalCpuRqOnly => saw_local_rq = true,
                FineLockDomain::TargetedWakeRq => saw_target_rq = true,
                FineLockDomain::GlobalLifecycle => saw_global = true,
            }
        }
        assert!(
            saw_lockless && saw_pt && saw_ht && saw_obj && saw_local_rq && saw_target_rq && saw_global,
            "七种 FineLockDomain 须全部被真实系统调用覆盖"
        );

        let (total, zero_all_rq, fine_or_lockless) = v2_dismantle_stats();
        assert_eq!(total, REGISTRY.len());
        assert_eq!(zero_all_rq, total);
        assert_eq!(fine_or_lockless, 51);
        assert!(fine_or_lockless > total / 2);
    }

    /// 调度器系统调用：`thread_yield` / `thread_sleep` 落 `LocalCpuRqOnly`，
    /// `start` / `setattr` / `suspend` 落 `TargetedWakeRq`，全部脱离全局大锁与全核 RQ 预锁。
    #[test]
    fn v2_scheduler_syscalls_local_cpu_rq_only() {
        for nr in [0x37u32, 0x3F] {
            let p = plan_of_v2(nr);
            assert_eq!(p.domain, FineLockDomain::LocalCpuRqOnly, "nr={nr:#04x}");
            assert!(!p.needs_global_kern_lock, "nr={nr:#04x}");
            assert!(!p.prelocks_all_rqs, "nr={nr:#04x}");
        }
        for nr in [0x32u32, 0x35, 0x3C, 0x3E] {
            let p = plan_of_v2(nr);
            assert_eq!(p.domain, FineLockDomain::TargetedWakeRq, "nr={nr:#04x}");
            assert!(!p.needs_global_kern_lock, "nr={nr:#04x}");
            assert!(!p.prelocks_all_rqs, "nr={nr:#04x}");
        }
    }

    /// IPC / 等待 / Pager 族：`channel_send`/`recv`/`recv_n`、`object_wait_one`/`many`/`signal`
    /// 与 pager 供给三号落 `PerObjectWait`，彻底解除全局锁与全核 RQ 预锁。
    #[test]
    fn v2_ipc_and_wait_syscalls_per_object_wait() {
        for nr in [0x04u32, 0x05, 0x06, 0x21, 0x23, 0x24, 0x52, 0x53, 0x57] {
            let p = plan_of_v2(nr);
            assert_eq!(p.domain, FineLockDomain::PerObjectWait, "nr={nr:#04x}");
            assert!(!p.needs_global_kern_lock, "nr={nr:#04x}");
            assert!(!p.prelocks_all_rqs, "nr={nr:#04x}");
        }
    }

    /// VMO / VMAR 内存族：VMAR 落 `PerAsPtOnly`，VMO 落 `PerProcessHandleTable`，
    /// 全部脱离全局 `KERN_LOCK` 且零全核 RQ 预锁。
    #[test]
    fn v2_vmo_and_vmar_fine_domains() {
        for nr in [0x16u32, 0x17, 0x18, 0x19] {
            let p = plan_of_v2(nr);
            assert_eq!(p.domain, FineLockDomain::PerAsPtOnly, "vmar nr={nr:#04x}");
            assert!(!p.needs_global_kern_lock);
            assert!(!p.prelocks_all_rqs);
        }
        for nr in [0x11u32, 0x12, 0x13, 0x14, 0x15, 0x1A, 0x1B, 0x1C] {
            let p = plan_of_v2(nr);
            assert_eq!(
                p.domain,
                FineLockDomain::PerProcessHandleTable,
                "vmo nr={nr:#04x}"
            );
            assert!(!p.needs_global_kern_lock);
            assert!(!p.prelocks_all_rqs);
        }
    }

    /// 无锁快路径与未注册号兜底：已降档无锁号与 `cprng_draw` 落 `Lockless`，
    /// 未注册号与高编号均安全返回 `Lockless` / 无全局锁 / 无全核预锁。
    #[test]
    fn v2_unregistered_and_lockless_fallback() {
        for nr in [0x61u32, 0x40, 0x87, 0x89, 0x42, 0x4A, 0x4B, 0x77, 0x78, 0x79] {
            let p = plan_of_v2(nr);
            assert_eq!(p.domain, FineLockDomain::Lockless, "nr={nr:#04x}");
            assert!(!p.needs_global_kern_lock);
            assert!(!p.prelocks_all_rqs);
        }
        for nr in [0x00u32, 0x07, 0x85, 0xFF, 0x100, 0xDEAD, u32::MAX] {
            let p = plan_of_v2(nr);
            assert_eq!(p.nr, nr);
            assert_eq!(p.domain, FineLockDomain::Lockless);
            assert!(!p.needs_global_kern_lock);
            assert!(!p.prelocks_all_rqs);
        }
    }

    /// `svc_exit_clean_v2` 精确清账律：无 `HELD_STATE_BITS` 豁免（bit6/bit7 已回归为
    /// 64 位 `HeldLockMask` 的真实 RQ 锁位，不再与冻结/限流状态位混用）。
    #[test]
    fn v2_exit_clean_exact_no_state_mask() {
        let samples = [
            0u64,
            1u64 << 0,
            1u64 << 2,
            1u64 << 4,
            0x40u64,
            0x80u64,
            0xC0u64,
            (1u64 << 63) | (1u64 << 3) | (1u64 << 0),
        ];
        for m in samples {
            assert!(svc_exit_clean_v2(m, m), "mask={m:#x}");
        }
        // v1 中的 bit6(0x40)/bit7(0x80) 状态位在 v2 不再豁免，残留即红。
        assert!(!svc_exit_clean_v2(0x40, 0));
        assert!(!svc_exit_clean_v2(0x80, 0));
        assert!(!svc_exit_clean_v2(0xC0, 0));
        assert!(!svc_exit_clean_v2(0x2E | 0x80, 0x2E));
        // 高核 RQ 位泄漏或提前放锁均红。
        assert!(!svc_exit_clean_v2(1u64 << 63, 0));
        assert!(!svc_exit_clean_v2(0, 1u64 << 63));
        assert!(!svc_exit_clean_v2((1u64 << 4) | (1u64 << 19), 1u64 << 4));
    }

    /// `svc_hook_clean_v2` 钩子清账律：仅放行 `svc_mask` 与显式 `table_bit`，
    /// 越界高核位与原 v1 状态位（bit6/bit7）一律判泄漏。
    #[test]
    fn v2_hook_clean_within_mask_and_table_exempt() {
        let table_bit = 1u64 << 2; // 对齐 HeldLockMask::BIT_TABLE
        let rq_cpu15 = 1u64 << (4 + 15);
        let rq_cpu59 = 1u64 << 63;

        // 恰等声明、子集（提前放锁）、带表锁位均合法。
        let svc_mask = (1u64 << 0) | rq_cpu15;
        assert!(svc_hook_clean_v2(0, svc_mask, table_bit));
        assert!(svc_hook_clean_v2(svc_mask, svc_mask, table_bit));
        assert!(svc_hook_clean_v2(1u64 << 0, svc_mask, table_bit));
        assert!(svc_hook_clean_v2(svc_mask | table_bit, svc_mask, table_bit));
        assert!(svc_hook_clean_v2(table_bit, 0, table_bit));

        // 越界结构锁位（含高核 RQ 位）判泄漏。
        assert!(!svc_hook_clean_v2(svc_mask | rq_cpu59, svc_mask, table_bit));
        assert!(!svc_hook_clean_v2(rq_cpu59, 0, table_bit));

        // v1 状态位 0x40 / 0x80 不再豁免（状态已拆入 TaskInhibitWord）。
        assert!(!svc_hook_clean_v2(0x40, 0, table_bit));
        assert!(!svc_hook_clean_v2(0x80, 0, table_bit));
        assert!(!svc_hook_clean_v2(svc_mask | 0x80, svc_mask, table_bit));

        // table_bit == 0 时表锁位也不豁免。
        assert!(!svc_hook_clean_v2(table_bit, 0, 0));
    }

    // ---- SvcLockPlanV2 的分类完整性与无遗漏（sched-lock 车道，急单 URG-20261207-052525-2929f2
    //      点名的对象当时还没进基线，随 #62 Wave 2〔cffe66798〕并基进来后补巡）----

    /// v2 新放开的无锁号（v1 里要持 `KERN_LOCK`、v2 里不持任何全局锁的号）：恰是下面这几个。
    /// 每一个的共享面由它自己那把锁或 copy 链自带的 per-AS PT 锁窗接管
    /// （`kernel/src/syscall.rs` 的 `copy_to_user`：走查与 store 同窗，S-4 4-2 §A113）：
    /// - `0x42 cbox_drain`：黑匣子账读 + `copy_out_u32` / `copy_to_user`（PT 锁窗自带）。
    ///   v1 的 TABLE 是 S-4 4-2 之前「无锁走查页表」时期的判例（刀 1 初判 NONE 为漏审、
    ///   刀 2 回改）——copy 链改成同窗持锁之后，v1 那条注记已陈旧，v2 归无锁与之不冲突。
    /// - `0x89 cprng_draw`：独立 CPRNG 锁 + 同一条 PT 锁窗 copy 链。
    /// - `0x4A` / `0x4B` / `0x77` / `0x78` / `0x79`：未实现桩，恒返 `-ENOTSUP`。
    ///
    /// 律：v1 的 NONE 号在 v2 必是无锁；v2 的无锁号要么是 v1 的 NONE，要么在上表——
    /// 再放开一个号必须有意识地往这里加一行。分类分布一并钉住（手数，七域之和须等在册号数）。
    #[test]
    fn v2_lockless_is_v1_none_plus_named_allowlist() {
        const V2_NEWLY_LOCKLESS: [u32; 7] = [0x89, 0x42, 0x4A, 0x4B, 0x77, 0x78, 0x79];
        for &(nr, v1_class) in REGISTRY {
            let p = plan_of_v2(nr as u32);
            let v2_lockless = p.domain == FineLockDomain::Lockless;
            if v1_class == SVC_CLASS_NONE {
                assert!(v2_lockless, "v1 无锁的 {nr:#04x} 在 v2 必须仍是无锁");
            }
            if v2_lockless && v1_class != SVC_CLASS_NONE {
                assert!(
                    V2_NEWLY_LOCKLESS.contains(&(nr as u32)),
                    "{nr:#04x}：v1 持 KERN_LOCK、v2 却无锁——不在放行名单里"
                );
            }
        }
        for nr in V2_NEWLY_LOCKLESS {
            assert_eq!(plan_of_v2(nr).domain, FineLockDomain::Lockless, "名单里的 {nr:#04x} 须真无锁");
        }
        let count = |d: FineLockDomain| REGISTRY_V2.iter().filter(|p| p.domain == d).count();
        assert_eq!(count(FineLockDomain::Lockless), 10);
        assert_eq!(count(FineLockDomain::PerAsPtOnly), 4);
        assert_eq!(count(FineLockDomain::PerProcessHandleTable), 21);
        assert_eq!(count(FineLockDomain::PerObjectWait), 9);
        assert_eq!(count(FineLockDomain::LocalCpuRqOnly), 3);
        assert_eq!(count(FineLockDomain::TargetedWakeRq), 4);
        assert_eq!(count(FineLockDomain::GlobalLifecycle), 8);
        assert_eq!(
            10 + 4 + 21 + 9 + 3 + 4 + 8,
            REGISTRY_V2.len(),
            "七域分布之和须等在册号数"
        );
    }

    /// 未注册号在 v2 拿到的是无锁兜底计划。兜底计划自带调用方给的号、域也是 `Lockless`
    /// ——和一个在册的无锁号相比，三个字段一模一样。也就是说「内核装了、计划表漏了」
    /// 在 `plan_of_v2` 的返回值上看不出来，只会表现为那个号零锁直达；这条缺口由
    /// `registry_mirrors_kernel_install_no_omission` 直接对内核源码堵住。本测试钉兜底律
    /// 本身：在册号回在册条目，未注册号三字段恒为无锁语义，未注册号恰 256 − 在册数。
    #[test]
    fn v2_plan_fallback_only_for_unregistered_numbers() {
        for nr in 0u32..=255 {
            let p = plan_of_v2(nr);
            assert_eq!(p.nr, nr, "plan_of_v2 必回调用方的号");
            match REGISTRY_V2.iter().find(|e| e.nr == nr) {
                Some(entry) => assert_eq!(p, *entry, "在册 {nr:#04x}：须回在册条目"),
                None => {
                    assert_eq!(p.domain, FineLockDomain::Lockless, "未注册 {nr:#04x} 兜底须无锁");
                    assert!(!p.needs_global_kern_lock, "未注册 {nr:#04x}");
                    assert!(!p.prelocks_all_rqs, "未注册 {nr:#04x}");
                }
            }
        }
        let unregistered = (0u32..=255)
            .filter(|nr| !REGISTRY_V2.iter().any(|e| e.nr == *nr))
            .count();
        assert_eq!(unregistered, 256 - REGISTRY_V2.len());
        // 在册的无锁号与未注册号，计划的三字段无法区分——这就是无遗漏律必须直接对
        // 内核源码执法的原因。
        let (a, b) = (plan_of_v2(0x61), plan_of_v2(0x00));
        assert_ne!((a.nr, REGISTRY_V2.iter().any(|e| e.nr == a.nr)), (b.nr, true));
        assert_eq!(
            (a.domain, a.needs_global_kern_lock, a.prelocks_all_rqs),
            (b.domain, b.needs_global_kern_lock, b.prelocks_all_rqs)
        );
        // 高于 u8 域的号一律兜底。
        for nr in [0x100u32, 0xDEAD, u32::MAX] {
            assert_eq!(plan_of_v2(nr).domain, FineLockDomain::Lockless);
        }
    }

    /// v2 清账两律的逐位 oracle：`svc_hook_clean_v2` ⇔ `held` 里凡置位的位都在 `svc_mask`
    /// 或 `table_bit` 之内（低八位全组合 × 掩码全组合 × 四种表位，另抽高核 RQ 位与 bit 63）；
    /// `svc_exit_clean_v2` ⇔ 两个掩码逐位相等，且清账 ⇒ 钩子干净（表位非零时也成立）。
    #[test]
    fn v2_clean_laws_bitwise_oracle() {
        fn bits_set(v: u64) -> impl Iterator<Item = u32> {
            (0..64).filter(move |b| v >> b & 1 == 1)
        }
        for held_low in 0u64..256 {
            for mask_low in 0u64..256 {
                for table_bit in [0u64, 1 << 2, 1 << 5, 1 << 63] {
                    for extra in [0u64, 1 << 63, (1 << 4) | (1 << 20)] {
                        let held = held_low | (extra & !mask_low & !table_bit);
                        let m = mask_low;
                        let mut hook_expect = true;
                        for b in bits_set(held) {
                            if m >> b & 1 == 0 && table_bit >> b & 1 == 0 {
                                hook_expect = false;
                            }
                        }
                        assert_eq!(
                            svc_hook_clean_v2(held, m, table_bit),
                            hook_expect,
                            "held={held:#x} mask={m:#x} table={table_bit:#x}"
                        );
                        let exit_expect = held == m;
                        assert_eq!(
                            svc_exit_clean_v2(held, m),
                            exit_expect,
                            "held={held:#x} mask={m:#x}"
                        );
                        if exit_expect {
                            assert!(svc_hook_clean_v2(held, m, table_bit));
                        }
                    }
                }
            }
        }
    }
}
