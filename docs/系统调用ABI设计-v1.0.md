# 系统调用 ABI 设计

> 版本：**1.0**（v1.0）｜2026-11-06

> 决策依据见 `架构决策.md` #11、#14、#20、#28。本文件给出**具体编号表**（验证规模）、补齐缺口（pager/futex/异常/namespace）、写明 **POSIX 子集边界**。

## 1. 规模：中等偏上（总数 ~30–45，v1 核心 ~26）

内核只暴露：**对象生命周期 + 同步原语 + 基础内存/线程**。
FS / 网络 / 驱动主体**不走 syscall**，走 IPC 到用户态服务（`/svc/fs`、`/svc/net`、`/dev/*`）。

- 审视后修正：原"~20–30"低估了对象丰富度。**总数 ~30–45**，但用 `object_*` 泛型合并（signal/wait/get_info 不按对象类型各开一个），且 **v1 只需 ~26 个**（见末尾阶段化）。
- 不学 seL4 的 4 原语（太极端）；不学宏内核的 100+。

## 2. 调用约定（ARM64）

- 触发：`SVC #0`（EL0 → EL1 同步异常）。
- 寄存器：`x0 = syscall 号`，`x1..x6` 为参数（v1 实际 ≤6 参），`x7` 预留；返回 `x0`（0 成功 / 负错误码，handle 也走 x0）。
- 大结构/缓冲：经 VMO 指针或用户指针（内核 `copy_from/to_user`，带权限/边界校验）。
- **syscall 边界（C-ABI 约定，两端皆 Rust）**：入口汇编 → Rust 内核；两端都用 `extern "C"` + `#[repr(C)]` 封装同 ABI（Rust ABI 不稳定）。
- 快路径**零分配**；全可抢占下注意 syscall 中的可重入与抢占点。

## 3. 能力检查（纯能力的体现）

几乎每个 syscall **首参是 handle**。内核：查 handle 表 → 校验对象类型 + 权限位 → 才执行。**无 handle 无访问**；权限不足返回 `-EACCES`。

## 4. syscall 编号表（草案，分阶段）

> "阶段"列对照 `架构决策.md` #20：v1=单核+抢占点+无 demand paging。
> "执法起始"列 = 该 syscall **现行权利门控集**开始执法的日期（`tools/abi.toml` `enforced_since` 单源生成，路线图 P1-4）；`—` = 无权利门（零 handle / need=0 几何惯例）或未标注。

<!-- @gen:syscalls begin -->
| 号 | syscall | 说明 | 阶段 | 执法起始 |
|----|---------|------|------|----------|
| **handle / 通用对象** |||||
| 0x01 | `handle_close` | 关闭 handle | v1 | — |
| 0x02 | `handle_duplicate` | 复制（权限 ⊆ 原） | v1 | 2026-11-13 |
| 0x03 | `handle_replace` | 原子替换 handle 槽 | v1 | — |
| 0x04 | `object_wait_one` | 等单个对象上的信号 | v1 | — |
| 0x05 | `object_wait_many` | 等多个对象 | v1 | — |
| 0x06 | `object_signal` | 泛型置/清信号（Event/Interrupt/Job） | v1 | 2026-10-16 |
| 0x07 | `object_get_info` | 查询对象信息（topic 分派） | v2 | — |
| **内存 / VMO / Vmar** |||||
| 0x11 | `vmo_create` | 建内存对象（匿名后备；options 合法位 = bit0 `VMO_OPT_DEMAND` / bit1 `VMO_OPT_CONTIGUOUS` / bit2 `VMO_OPT_PINNED`——DEMAND 与 bit1、bit2 任一同时置位 → -EINVAL，三位之外的位 → -EINVAL；size ∈ (0, 128MiB]：size 为 0 → -EINVAL，超限 → -ENOMEM；默认授 READ、WRITE、MAP、DUPLICATE、TRANSFER，DEMAND 另授 SET_POLICY） | v1 | — |
| 0x12 | `vmo_commit` | 提交物理页（eager VMO 面直接分配；demand VMO 供给链自 commit——G4-1 起） | v1 | 2026-10-15 |
| 0x13 | `vmo_decommit` | 归还页 | v1 | 2026-10-15 |
| 0x14 | `vmo_read` | 内核中介读（非映射访问） | v1 | 2026-10-15 |
| 0x15 | `vmo_write` | 内核中介写 | v1 | 2026-10-15 |
| 0x1C | `vmo_cache_op` | 非一致性 DMA 数据缓存维护（F0-4：CLEAN/INVALIDATE/CLEAN_INVALIDATE 按 CTR_EL0.DminLine 直映 dc cvac/civac + dsb sy；RIGHT_READ/WRITE 门控） | v1 | 2026-11-20 |
| 0x16 | `vmar_map` | VMO 映射进区间 | v1 | 2026-10-16 |
| 0x17 | `vmar_unmap` | 解除映射（与 vDSO 页区间相交 -EINVAL） | v1 | 2026-10-15 |
| 0x18 | `vmar_protect` | 改权限（与 vDSO 页区间相交 -EINVAL） | v1 | 2026-10-15 |
| 0x19 | `vmar_allocate` | 建子区间 | v1 | 2026-10-15 |
| 0x1A | `vmo_get_size` | 查容量（出参 `*size`，**页对齐**——create 即取整非 blob 实长；门控仅类型不查权利位 need=0，同 wait「等待不需权利」；G-eco svcmgr 消费 rootfs 需要 cpio 总长） | v1 | — |
| 0x1B | `vmo_get_phys` | 查字节物理地址（出参 `*pa` = 所在页后备 PA + 页内偏移；匿名 VMO 该页须已 commit，MMIO 窗口 = pa_base+offset；门控 RIGHT_READ，`vmo_get_size` 仍是仅类型门控 need=0；PA 是 u64 出参 8 字节宽） | v1 | 2026-11-12 |
| **pager** |||||
| 0x21 | `pager_supply_pages` | 用户态 pager 给 demand VMO 供给一页：入参 vmo（目标，须持 RIGHT_SET_POLICY）+ src（源 VMO 句柄，0 = 填零页）+ src_off（源内页偏移） | v1 | 2026-11-06 |
| 0x22 | `pager_op_range` | 脏页/换出通知 | v3 | — |
| 0x23 | `pager_supply_mapped` | 用户态 pager 给 demand VMO 供给一页（delta 恒等选源）：入参 vmo（目标，须持 RIGHT_SET_POLICY）+ src（源 VMO 句柄，0 = 填零页）+ delta（源页偏移 = demand 页偏移 + delta，congruent ELF 段装载形） | v1 | 2026-11-07 |
| 0x24 | `pager_supply_mapped_table` | 用户态 pager 批供：入参 tbl（PagerWindow{dv:u32, sv:u32, delta:i64} 16B/项 repr(C) 数组）+ n（∈[1,32]）——多窗一次收货，rc = count-wins：>0 = 供给成功页数（部分成功部分计、不回滚），0 供才报 errno | v1 | 2026-11-08 |
| **进程 / 线程** |||||
| 0x31 | `process_create` | 建进程 + 出 root Vmar（双出参；job v1 恒 0） | v1 | — |
| 0x32 | `process_start` | 启动首线程（entry/sp；bootstrap = 迁入子进程表的首能力 handle，子入口 x0 收到子表新值；第 6 参 tls_desc = 装载侧 TLS 四元组描述符指针（2026-11-22 add-only），null=缺席，经子入口 x2..x5 递 crt0）；非零 bootstrap 须持 RIGHT_TRANSFER，缺则 -13 | v1 | 2026-11-24 |
| 0x33 | `process_exit` | 退出 | v1 | — |
| 0x34 | `thread_create` | 建线程（未启动，入口随 process_start） | v1 | 2026-10-15 |
| 0x35 | `thread_start` | 投入运行（非首线程——首线程随 process_start；T-1 扩参 entry/sp/arg，Zircon zx_thread_start 同形） | v1 | 2026-10-28 |
| 0x36 | `thread_exit` | 线程退出 | v1 | — |
| 0x37 | `thread_sleep` | 睡到 deadline（nanosleep 等价） | v1 | — |
| 0x38 | `thread_set_priority` | 设优先级（受 SET_POLICY）。**intent 设置复用此号扩参或 add-only 新号，P3 草案 v0 定（ADR #42）** | v2 | — |
| 0x39 | `thread_set_deadline` | 设截止期（软实时） | v2 | — |
| 0x3A | `process_get_exit_code` | 查进程退出码（`*code` = i32 出参；未退 → -EAGAIN，poll 语义——先 wait TERMINATED 再查；末线程 fault 杀为负故障码） | v1 | — |
| 0x3B | `process_terminate` | 外部终止进程：`code` 落为该进程退出码；目标走与自退出同一收口（TERMINATED 唤醒 / 子表 drain / 任务摘队入 REAPQ），不开第二退出面。多核参与态下对核环上的线程只被标记，由它所在的核在下一个调度点或闲窗消费；调用在内核里等到进程退了才返（返 0 ⟺ 进程已退）。终止发起之后 thread_start → -EBADSTATE。门控 Process **MANAGE**；自杀 → -EBADSTATE（退自己走 process_exit）；已退 → -EBADSTATE；已 start 而群杀三处（SLEEPQ、双环、对核偷取无归属窗）皆空或杀数加首标数不足活线程数 → -EBUSY（可重试；进程仍在），三处皆空而进程已退 → 0；等对核消费到帽进程仍活 → -EBUSY（内核缺陷，另打一行）。 | v1 | 2026-10-28 |
| **调度 1.1（S0–S3 ABI）** |||||
| 0x3C | `sched_setattr` | 声明/更新调度属性（weight/policy/intent/reserve/cap/deadline/budget/period）；目标 Thread 覆盖 / Process 默认；size 超界且尾部非零 → -E2BIG | 1.1 | 2026-11-06 |
| 0x3D | `sched_getattr` | 查询 effective 调度属性（Thread = Process 默认 ∪ Thread 覆盖；declared/source 走 telemetry；size 前向兼容） | 1.1 | 2026-11-06 |
| 0x3E | `process_suspend` | 冻结 Process/Thread，出 SuspendToken；options bit0 = SINGLE_THREAD；解冻 = handle_close(token) | 1.1 | 2026-11-06 |
| 0x3F | `thread_yield` | 主动让出当前时间片；无 handle，等价内核 yield_now；无可跑任务立即返回 0 | 1.1 | — |
| **调度遥测**（调度彻底计划 CP-08——util 信号通道首环，OQ-8 通道形态首裁） |||||
| 0x40 | `sched_util_snapshot` | per-CPU util EWMA 快照读（0..=1024——与 Topo::capacity/EM capacity 同尺度；sched/src/util.rs 生产侧唯一读出口 cpu_util 的用户态面）。入参 util（u32 LE 数组出参）+ count（槽位数）；count < 内核核数 → -EINVAL，≥ 则只写实数槽、余槽不动；返回 >0 = 实写槽位数（恰 = 内核 UTIL_NR_CPU，调用方以此探核数），负 = errno。零 handle 零权利位（系统级遥测读面——统计信号非对象内容；单用户仿真系统无能力框架）。拉模式（pull）——消费方轮询节奏自定，频率裁决单点归 PM 服务 | v1 | — |
| **异常** |||||
| 0x41 | `thread_create_exception_channel` | 用户态异常上报通道 | v2 | — |
| 0x42 | `cbox_drain` | 黑匣子崩溃记录排液：`buf/cap` 收全量快照（12B 头 {ver,total,stored} + 存量记录按 seq 升序、104B/条），`*out_len` 出参字节数。cap==0 = 尺寸查询（返 0）；cap 不足 → -ENOMEM 不部分写。快照非消费——记录永驻至槽位轮转，排液方自持 seq 去重。 | v1 | — |
| **开机进度**（开机双模式——开机事件环投递口，契约 2026-11-30 §6.2） |||||
| 0x43 | `boot_event` | 开机事件环投递与角色授予，按首参分两用。`hproc_or_0 == 0` 是投递：要求调用方进程的 `boot_role` 为真（否则 -EACCES；无进程面同 -EACCES），`id` 必须是用户态可投的阶段 20..=28（否则 -EINVAL），内核查词表、盖 CNTVCT 时戳入环、返回 0；真值由表算出，投递者不自带数值。`hproc_or_0 != 0` 且 `id == 0` 是授予，认创建者身份两形：Thread 句柄持 RIGHT_SET_POLICY（thread_create 给创建者的出生权，落的是该线程所属进程的旗）或 Process 句柄持 RIGHT_MANAGE（process_create 给创建者的那把，process_start、process_terminate 同门）；两形都不是则 -EBADF（类型不符）或 -EACCES（缺权）；把该进程的 `boot_role` 置真并返回 0；`id != 0` → -EINVAL。角色是进程级旗标，不继承子进程（显式白名单：授予点在 berry-exec 的 `SpawnSpec.boot_role`，svcmgr 只在七个服务上置真）。读口在 0x84 telemetry_open op=6（对所有进程开放、只读）。零串口输出、不取打印锁 | v1 | 2026-11-30 |
| **安全隔离 / syscall 收紧** |||||
| 0x44 | `process_pledge` | 进程级系统调用位图单调收紧与受信任 `svc` 跳板区间锁定。`hproc == 0` 针对当前进程，`hproc != 0` 要求 Process 句柄持 `RIGHT_MANAGE`；`op = 0..=3` 将 `syscall_mask[op]` 与 `arg1` 按位与（只缩不扩，`NR_PROCESS_EXIT` 始终保留），`arg2` 须为 0；`op = 4` 单次不可逆锁定 EL0 `svc #0` 合法 PC 区间 `[arg1, arg2)`（4 字节对齐且不越 `USER_VA_END`，重设拒 `-EACCES`）。锁类 `SVC_CLASS_TABLE` | v1 | 2026-12-09 |
| **IPC / event / futex** |||||
| 0x51 | `channel_create` | 建端点对 | v1 | — |
| 0x52 | `channel_send` | 发消息 + handle 迁移；对端终局态（DEAD——外部引用归零即对死亡）拒发 -EBADSTATE（通道令牌永生刀 2026-11-23） | v1 | 2026-11-11 |
| 0x53 | `channel_recv` | 收消息 | v1 | 2026-10-16 |
| 0x54 | `event_create` | 建事件对象 | v1 | — |
| 0x55 | `futex_wait` | 用户态同步（pthread 基础） | v2 | — |
| 0x56 | `futex_wake` | 唤醒等待者 | v2 | — |
| 0x57 | `channel_recv_n` | 排空式批量收消息（02 号 IPC 审计机会五：唤醒粒度与收割粒度失配——wait_many 一次醒，排空型消费者〔console/netd〕原逐发 syscall 重复付 SVC 入口结构锁窗 + caller_table + get_raw 门控 + 参数 I/O 全套窗）。`channel_recv_n(ch, msgs, k_max, *n_recv)`：内部循环既有 recv 原子序，每消息语义逐条保持（intent 结算/billing/insert_ref 入表 per-message），仅入口/门控/WRITABLE 唤醒摊到 k 条（唤醒自批量收尾一次广播——`recv_n_wake_needed` 门：弹 0 条不唤醒，纯广播一次覆盖全部腾槽）；返回 0 = 成功（实收数走 `*n_recv` 出参，0 = 队空 poll 语义同形）。`msgs` = 定长槽位数组（每槽 `nbytes:u64, nhandles:u64` 头 + 载荷/handle 值区，槽距 = 头 16 + 256 载荷 + 8×4 handle 值 = 304B）；`k_max ∈ 1..=16`（0 或超帽 -EINVAL no-panic 前置）。同步往返型服务（echo/talker）无收益不强制迁移 | v1 | 2026-11-18 |
| **时间 / 定时器** |||||
| 0x61 | `clock_read` | 读单调/壁钟 | v1 | — |
| 0x62 | `timer_create` | 建定时器对象 | v2 | — |
| 0x63 | `timer_set` | 设定时刻 + timer slack 三元组（deadline_ns, slack_ns, slack_policy）——v1 单形 LATE-only | v1 | — |
| **进程资源账**（CP-14 stats 查询面 v1——按进程聚合的运行账快照） |||||
| 0x64 | `process_stats` | 按进程聚合的运行账快照：`process_stats(hproc, *stats)`——56B `ProcessStatsV1{version, live_threads, cpu_ticks, switches, wakes, energy_uj, mem_bytes, rsv}`。门控 = Process 句柄持 RIGHT_MANAGE（资源账是受保护内容非几何面）；聚合面 = 三并集在役任务（SLEEPQ+RQ0+RQ1——`for_each_inflight_task` 与 0x84 op=4 同面）按 `proc_tag == &Process.ht` 过滤，Σ 四原子字段（cpu_ticks/switches/wakes/energy_uj）。内存域（Wave 2CR）= 本表在册 VMO 的去重后已提交字节和（duplicate/别名槽按 ObjRef 指针去重；MMIO 窗口恒全量已提交；匿名/连续账按 `slot_pfn != 0` 计）。锁类 SVC_CLASS_SQ_RQ_TABLE（三并集走查须 SQ+RQ0+RQ1 正序预取——0x84 op=4 同律；表三门控在 caller_table/get_raw）。消费面：`berryctl stats [--json]`（self_proc_h 自描述对直调；默认人读单行 / `--json` 纯净 stdout 单对象）。add-only UserDebug 扩展：同一 0x64 号接受 magic=`0x42484431` 的 `HandleDumpV1` 缓冲，仅由显式 debug gift channel 的 svcmgr 使用，返回槽位/对象类型/rights 与 opaque reference-match，不泄露内核地址或物理地址。 | v1 | 2026-12-09 |
| **电源管理**（CP-10 PM governor 写面） |||||
| 0x65 | `power_cap_commit` | PM 服务把聚合后的最终频率帽写进内核 DVFS 聚合器的 `CAP_SRC_PM` 槽：`power_cap_commit(hproc, tier, cap_khz)`。门控 = Process 句柄持 `RIGHT_MANAGE`（PM 服务自持句柄——berry-power 的 gift[2] 自描述对已给 MANAGE）；`tier` = 0..=3（Little/Mid/Big/Prime），越界 → `-EINVAL`；`cap_khz` = 0 解除本来源限频、>0 上限（内核聚合面取非零最小值）；锁类 `SVC_CLASS_TABLE`（表门控 + DVFS 原子写——无 SQ/RQ 面） | v1 | 2026-12-09 |
| 0x66 | `power_uclamp_commit` | PM 服务把全局 UClamp 下限写进内核调度器：`power_uclamp_commit(hproc, uclamp_min)`。门控 = Process 句柄持 `RIGHT_MANAGE`（PM 服务自持句柄——berry-power 的 gift[2] 自描述对已给 MANAGE）；`uclamp_min` = 0 解除本来源提频、1..=1024 全局下限（所有任务的 effective_uclamp_min 与它取 max，再受各自 uclamp_max 钳位——不破后台/维护档的上限钳位）；越界 → `-EINVAL`；锁类 `SVC_CLASS_TABLE`（表门控 + 调度原子写——无 SQ/RQ 面） | v1 | 2026-12-09 |
| **设备**（因"用户态为主+关键暂留"留内核） |||||
| 0x71 | `interrupt_create` | 建 IRQ 对象 | v2 | — |
| 0x72 | `bind_irq` | IRQ → signal 一个 Event | v2 | — |
| 0x73 | `map_device_memory` | Resource → 设备 MMIO 的 VMO | v2 | — |
| **命名空间**（路径式） |||||
| 0x81 | `namespace_open` | `open("/svc/fs")` → handle | v3 | — |
| 0x82 | `namespace_mount` | 服务把 channel 挂到路径 | v3 | — |
| **策略注入 / 遥测**（AI 调度，见 `AI调度设计-v1.0.md`） |||||
| 0x83 | `policy_bind` | 注册 AI 策略注入通道（共享环，SET_POLICY）。op 域 add-only 扩至 9：op=1 COMMIT / op=2 STATUS / op=3 PROMOTE / op=4 DEMOTE / op=5 UNBIND / op=6 SHADOW_COMMIT / op=7 PROFILE_COMMIT（IntentProfile 六行整表运行时换装）/ op=8 PRESSURE_COMMIT（运行期压力 16B 快照换装 + 即时重投影）/ op=9 BAND_COMMIT（band 位写路——`PolicyBandEntryAbi` 16B 合并式换装：活跃快照整份拷贝 + 逐键改 band，既有键保 weight/EPP/placement、缺席键 band-only 插入，band=0 撤销覆盖；值域 0..=4）；op=7 / op=8 不吃 AI advisor 门（平台档位/设备情况面非 AI 策略注入，资格仍由 auth MANAGE 门把守）；op=9 消费面 = `class_of_task`（`Task.band_hint` 优先于 `intent_effective`——策略面意见高于 intent 派生），berry-sys `PolicyBandEntry` + `berry_policy_bind_band` 包装在册 | v3 | 2026-11-11 |
| 0x84 | `telemetry_open` | 打开遥测环（只读）。翻真首域（阶段五第 16 步）：op=0 klog 快照——telemetry_open(op, buf, len) 读内核日志字节环（per-CPU 双环 CPU 序拼接、环内旧→新、每环贡献最新 min(环内有效字节扣除 128B 热尾容错窗, 余量) 字节），返回实写字节数（0 = 两环皆空/读窗不稳的诚实空，常态 >0）；三拒面：op 域外 -ENOTSUP（op 域 add-only 四档在册：op=1 memstat 定长 40B 五域〔2026-11-19 遥测刀、bsh free 消费〕；op=2 双族环快照〔2026-11-19 环读口刀——32B 轻头+每环 24B 段描述符+变长载荷，SwitchRec/WakeRec CPU 序段序旧→新整条截尾、逐环一致跨环尽力一致、降级段 count=0 total 照出，berryctl trace 消费〕；op=3 WakeSrc 槽表纯镜像〔2026-11-19 槽表刀——40B 轻头+128×64B 定长十字段平镜像、行号即源值、Σ行wakes≥wake_acct_n 装配不变式、逐字段独立原子读非一致快照（单调族无撕裂）、trace_off 表照出，berryctl powertop 消费〕；op=4 进程账快照〔2026-11-22 遥测进程账读口 op4 刀——40B 轻头 ProcStatHdrV1 七域（version、hdr_bytes、rec_size、rows、seen、cntfrq、now_vct）＋定宽 40B 行 ProcStatRecV1 九域（comm、name_id、state、kern、home_cpu、intent、cpu_ticks、switches、wakes）按行数变长、帽 128 行满载 5160B、per-TASK 行粒度、同窗一致快照（SQ、RQ0、RQ1、KL 四锁窗——0x84 族首例）、在跑段未结算为 cpu_ticks 诚实上界、计数器族常开 trace_off 同值、锁类 SQ_RQ_TABLE（原 TABLE）、bsh ps 与 berryctl ps --json 消费〕；op=5 klog 跟随读〔2026-11-30 开机双模式滚日志面——48B 头 KlogFollowHdr{cur0,cur1,pos0,pos1,gap,n0,n1,rsv}（契约文本写 40B、字段表之和 48B，按字段表落——单源 berry-telface KLOG_FOLLOW_HDR），调用方填 cur*（首次 0 = 从环尾最新处开始），内核逐 CPU Acquire 读 pos 快照、cur 落后超过环长置 gap 从最旧起、否则拷 [cur,pos) 增量到头后按 CPU 序，不丢 128B 热尾，回填 pos/n/gap，返回实写总字节（含头），guifbd bootlog 面消费〕；op=6 开机事件环读〔2026-11-30 开机双模式——16B 头{cursor u64,保留零}+BootRec{id u32,arg u32,t_ns u64}16B/条，返回自 cursor 起新记录条数并回填新 cursor，游标落后超过环长（256）从最老一条起给，所有进程可读，guifbd 开机面消费〕；op=7 双族环快照 V2〔2026-12-08 Wave 2BP——布局与 op=2 同形、头 `version=2/ring_cpus=16`、段数 32（2 族 × 16 CPU），内核内部 `NCPUS=16` 全槽写；V1 op=2 ABI 冻结仍只导前 2 环，全域读口走本 op；`berry_telemetry_rings_snapshot_v2` 封装在册；berryctl trace 默认走本 op，`--v1` 钉旧面，内核不识时自动回退 V1〕；op=8 klog 跟随读 V2〔2026-12-08 Wave 2BR——16 核全域；328B 头 KlogFollowHdrV2{cur[16],pos[16],gap,n[16],rsv}，字段语义与 op=5 同构、数组 16 槽；内核逐 CPU Acquire 读 pos 快照、cur 落后超过环长置 gap 从最旧起、否则拷 [cur,pos) 增量到头后按 CPU0..15 序，不丢 128B 热尾，回填 pos/n/gap，返回实写总字节（含头）；V1 op=5 ABI 冻结仍只导前 2 环，全域读口走本 op；`berry_telemetry_klog_follow_v2` 封装在册；guifbd bootlog 文字面默认走本 op〕）、len 门按臂分述（op=0：len=0 或超 16KiB → -EINVAL；op=1/2/3/4：len<冻结下限 40/32/40/40 → -EINVAL、无上帽——变长填充返回值自证；op=5：len<48 → -EINVAL；op=6：len<16 → -EINVAL；op=7：len<32 → -EINVAL、无上帽——变长填充返回值自证；op=8：len<328 → -EINVAL、无上帽——变长填充返回值自证）、copy_out 失败 -EFAULT（已写段诚实保留）。零 handle 零权利位（系统级遥测读面——sched_util_snapshot 同族口径） | v3 | — |
| **安全 / 远程证明**（预留） |||||
| 0x85 | `berry_attest` | 远程证明预留位（SEC-01 件 11，底料 research/sec-notes/SEC-3）：本地取度量摘要 / quote——EAT/CBOR token 形态、PSA initial_attest 同思路；v1 在册未实现恒 -ENOTSUP（与未知号同形——ABI §8.0 永不 panic 执法） | v1 | — |
| 0x89 | `cprng_draw` | 从内核密码学级 ChaCha20 CSPRNG 抽取随机字节：`cprng_draw(buf, len)`，单次上限 4096 字节（`len > 4096` 返 `-EINVAL`，`len == 0` 幂等返 0）。熵源融合 bootloader 交接种子、ARMv8.5 `RNDR`（如有）与高精度 `CNTVCT_EL0` 抖动，自带 Fast-Key-Erasure 前向安全擦除。零 handle 零权利位。 | v1 | — |
| **信号**（POSIX 兼容——libc 协同式投递，A7-4） |||||
| 0x86 | `signal_send` | 向进程投信号：`h=0` → 当前进程（raise 面，零 handle 需求）；`h≠0` 门控 Process **MANAGE**。sig ∈ 1..=64 位置位 pending（幂等 = POSIX 标准信号合并语义）；目标非 Alive → -EBADSTATE。**不唤醒目标**——投递点在用户态（延迟档），内核零阻塞零解蔽零分配 | v1 | 2026-10-31 |
| 0x87 | `signal_take` | 原子取走当前进程 pending 集（swap(0) 语义——取后内核位清零）：`*pending` = u64 出参 8 字节（信号 n = 位 n-1）。libc 协同式投递的取货口；零 handle 面零权利位（「对象几何非内容」惯例） | v1 | — |
| **生态兼容（受限态原语）** |||||
| 0x4A | `restricted_enter` | 进入受限态（EL0 SAN 域——AArch64 PSTATE.PAN/x86-64 SMAP 硬件栅栏）；flags=0 预留 | v2 | — |
| 0x4B | `restricted_kick` | 将目标任务踢出受限态（紧急逃生/调试面）——target Handle + reason u32 | v2 | — |
| **Hypervisor（MicroVM 基础设施）** |||||
| 0x77 | `guest_create` | 创建 guest 物理地址空间（PAS）——入口=IPA 基址+大小；返回 guest Handle | v2 | — |
| 0x78 | `vcpu_create` | 创建 vCPU——绑定 guest Handle；返回 vcpu Handle（含 EL2 上下文槽） | v2 | — |
| 0x79 | `vcpu_run` | 运行 vCPU 直到事件（HLT/异常/IO）——返回 exit_reason；非阻塞式 | v2 | — |
| **电源**（guest 内关机最小闭环——桌面UX审计 02 号 M3） |||||
| 0x88 | `power_off` | 整机下电（PSCI SYSTEM_OFF 0x84000008 经 HVC conduit——QEMU TCG/KVM 均受理 `qemu_system_shutdown_request`，PM-10 §1.6 实读）。成功 = 不归（整机退出）；返回 -ENOTSUP = conduit 死（EFI handoff / 非 EL1 入口 / 无 PSCI——`off_supported` probe 缓存门）或固件拒收。零参数零出参。 | v1 | — |
<!-- @gen:syscalls end -->

**计数**：各阶段在册与已实现数以本节生成表和 `tools/abi.toml` `[meta]`（`nr_total`、`implemented`，`tools/gen_abi.py` 对表行数执法）为准，本文不写死总数；v1 在册未实现仅 0x85 `berry_attest` 远程证明预留位（恒 `-ENOTSUP`，SEC-01 件 11）；已实现号的入账：0x86/0x87 `signal_send`/`signal_take` 已随 A7-4 落地实现——门 C 裁定 A add-only，2026-10；0x21 `pager_supply_pages` v2 号激活——G4-2，2026-11；0x23 `pager_supply_mapped` 已随 X-3b 挂派发翻真——G4-4 门 C 裁 A add-only，2026-11；0x24 `pager_supply_mapped_table` 批供表批——X-6 刀① add-only，2026-11；0x88 `power_off` guest 内关机最小闭环——桌面UX刀D add-only，2026-11，PSCI SYSTEM_OFF 经 HVC、probe 缓存门诚实降级，v1 无门控随 I3 正规化；0x40 `sched_util_snapshot` CP-08 util 通道首环，2026-11；0x42 `cbox_drain` 黑匣子排液口——cbox 刀1〔跨根并回〕，2026-11；0x43 `boot_event` 开机事件环投递与角色授予——开机双模式 add-only，2026-11-30；0x57 `channel_recv_n` 排空式批量收消息——W3-Q97 机会五 add-only，2026-11-18；0x1C `vmo_cache_op` 非一致性 DMA 数据缓存维护——F0-4，#610 add-only，2026-11-20；**1.1 段（0x3C–0x3F；0x3C/0x3D/0x3F 已随 S1 收口；0x3E 进程全冻 + SINGLE_THREAD/FREEZE_READY 已随 S3-b 收口，全号 `implemented=true`）**；v2、v3 段按生成表分组在册；add-only 逐刀扩号已越过「~30–45」预算带——冻结纪律不变，见 §8.5。

> **调点调度 1.1（S1 三号已收口）**：`0x3C`/`0x3D`/`0x3F` 已入
> `tools/abi.toml` 并注册 handler（attr 存储/effective 查询/主动 yield）；`0x3E` 进程全冻与 `SINGLE_THREAD` 均已收口；新增 `-E2BIG`（-7）。语义见
> `docs/调点调度-v1.1.md` §7。

> **调试范围（非 ABI，已退役）**：`0xFE`（debug echo）/ `0xFF`（debug putchar）= 内核自测/金丝雀槽，**不冻结、不进 berry-sys**——**4-5a（2026-10）随 console 服务通道落地退役**：EL0 输出改走 `channel_send`（console 服务 drain 到 UART，真 IPC），两槽回落 `-ENOTSUP`（ktest A 段退役面断言在册；watchdog 用户活证改 `CONSOLE_DRAINED` 服务侧计数）。在册真号以 §4 生成表为准，与调试槽 `0xFE`/`0xFF` 不重叠；未知/未实现号（含退役槽引用）一律 `-ENOTSUP`——3-1 起内核执法（撤 2b-4「EL0 畸形号杀」临时政策，对齐 §8.0 承诺）。原 0x61/0x62 临时测试槽已让位 `clock_read`/`timer_create`（2026-10，3-1）。

> **0x85 `berry_attest` 预留位（SEC-01 §4.5 件 11，底料 `research/sec-notes/SEC-3`）**：远程证明（本地取度量摘要 / quote——EAT/CBOR token 形态、PSA `initial_attest` 同思路）号位按在册模式冻结预留；v1 **在册未实现**，内核派发回落 `-ENOTSUP`（与未知号同形——§8.0 永不 panic）。ktest B 段已立「在册未实现真号」`-ENOTSUP` 返值钉板（本号与五枚 v2 桩号 `0x4A`/`0x4B`/`0x77`/`0x78`/`0x79` 共六枚；沿用既有纪律——勿拿未知号 0x99 冒充，二者 `-ENOTSUP` 成因不同）。kernel 解冻同步义务已随 A7-4 履行：`syscall.rs` `install()` 注释已改口（在册与已实现数以 `tools/abi.toml` `[meta]` 为准——v1 在册未实现唯 0x85 预留位 `-ENOTSUP`；0x21 随 G4-2 激活）。

## 5. 错误码

统一 C 风格负数（posix-ish）：`-EINVAL` / `-ENOENT` / `-EACCES` / `-EBUSY` / `-ENOMEM` / `-ETIMEDOUT` / `-EBADF`（坏 handle）/ `-ENOTSUP` / `-EFAULT`（用户指针界检失败，3-2 起 `copy_from/to_user` 执法）/ `-EAGAIN`（非阻塞操作当下无货，3-4b 起 `channel_recv` 空队执法）。跨 FFI 安全（无异常、无 panic）。

## 6. POSIX 兼容库的子集边界（内核无 fork）

内核 ABI 保持自有形态；POSIX 是其上的一层**用户态兼容库**。明确边界：

| 支持 | 翻译到 |
|------|--------|
| `open/read/write/close` | Channel IPC 到 `/svc/fs` |
| `mmap/munmap/mprotect` | `vmar_map/unmap/protect` |
| `pthread`（mutex/condvar） | `futex_wait/wake` |
| `posix_spawn` | `process_create` + 传 handle |
| `socket` | Channel IPC 到 `/svc/net` |

| **v1 不支持** | 理由 |
|--------------|------|
| `fork()` | 本模型是 `process_create` + 显式能力传递，无"复制整个 AS+fd 表"语义。硬造需 CoW VMO + handle 全复制，工作量大且语义有坑。**v3+ 可选**用 CoW VMO 实现受限 fork。 |
| 信号异步中断语义（EINTR / 任意点抢占） | signal/kill/raise/pause/sigaction/sigprocmask **已随 A7-4 落地**（协同式延迟投递：内核 0x86/0x87 pending 位 + libc 投递点，POSIX 允许任意延迟档——`事件循环A7-4信号面实施设计草案-v1.0.md` §3.4 偏差清单）；不支持的是「阻塞调用被打断返 EINTR / compute 紧循环即时收号」的异步面 |

| **明确不做** | |
|--------------|------|
| 跑未修改 Linux 二进制 | 无 Linux syscall 号翻译层；不背这个包袱 |

> 移植 C 程序时优先用 `posix_spawn` / 显式 `process_create`，不要假设 `fork()` 可用。

> **服务协议是第三层 ABI**：channel 的 bytes 内核透传，但 `/svc/fs` 等服务的消息格式对两端是契约——协议头带版本字段、会话首消息协商版本。这层 in-band 可协商，比 syscall 层灵活得多，演进走「新版本号+协商」而非冻结。

## 7. 阶段化目标（v1 基线，对照 `架构决策.md` #20）

- **v1（在册与已实现数见 §4 生成表——T-1 后在册真语义全实现 + A7-4 `signal_send`(0x86)/`signal_take`(0x87) 落地（2026-10）+ G4-2 `pager_supply_pages`(0x21) v2 号激活 + G4-4 `pager_supply_mapped`(0x23) 挂派发翻真（2026-11，门 C 裁 A add-only；原预算 ~26，`thread_start`(0x35) 已随 T-1 多线程首刀落地）+ X-6 刀① `pager_supply_mapped_table`(0x24) 批供表批挂派发（2026-11，count-wins 多窗一次收货）+ 桌面UX刀D `power_off`(0x88) PSCI SYSTEM_OFF 关机最小闭环（2026-11，launcher 关机键 + berryctl power 消费面；v1 无门控随 I3 正规化）+ CP-08 `sched_util_snapshot`(0x40) util 快照读（2026-11）+ cbox 刀1 `cbox_drain`(0x42) 黑匣子排液口（2026-11，跨根并回）+ 开机双模式 `boot_event`(0x43) 开机事件环投递与角色授予（2026-11-30，add-only——投递按进程 `boot_role` 旗标、授予认创建者身份——Thread 句柄要 `RIGHT_SET_POLICY`、Process 句柄要 `RIGHT_MANAGE`；号面帽 46→47）+ W3-Q97 `channel_recv_n`(0x57) 排空式批量收消息（2026-11-18，机会五 add-only——k ≤ 16 槽距 304B 定长）+ F0-4 `vmo_cache_op`(0x1C) 非一致性 DMA 数据缓存维护（2026-11-20，#610 add-only——CLEAN/INVALIDATE/CLEAN_INVALIDATE 按 CTR_EL0.DminLine 直映，RIGHT_READ/WRITE 门控）；在册未实现唯 0x85 `berry_attest` 恒 `-ENOTSUP`（SEC-01 件 11，ktest B 段返值钉板在册））**：handle/object + VMO/Vmar 基础 + process/thread 基础 + channel/event + clock_read + demand paging 首形（0x21 `pager_supply_pages` 阻塞收货——G4-2）+ 电源（0x88）。足够跑通"首个用户进程 + 能力门控 syscall + 服务间 IPC + guest 内关机"。**intent 预埋（ADR #42，零新号）**：`thread_create`/`process_create` options 低 8 位 = intent 域 + `berry_intent` 枚举冻结（§8.1/§8.2）+ intent/标注来源/通胀计数器进遥测落盘。（测试关卡 G0–G2）
- **v2**：futex、timer、异常通道、调度策略、设备 syscall。（G3–G4；pager 首形已随 G4-2 提前入 v1——0x21 v2 号激活，v2 无 pager 面；脏页/换出通知 0x22 留 v3。）
- **v3**：namespace（open/mount）、**AI 策略注入/遥测控制 syscall**（`policy_bind`/`telemetry_open`，见 `AI调度设计-v1.0.md`）、完整 POSIX 兼容库（含受限 fork 探索）。（G4+）

## 8. v1 ABI 骨架（冻结合约）

编号表是"概念名"。真正落地是带 `berry_` 前缀的符号：**两端皆 Rust**，合约源是 Rust 的 `extern "C"` + `#[repr(C)]` 定义（内核侧 + `user/berry-sys` 镜像）；`.h` 是派生产物（供 C 程序 / POSIX 库侧用）。本节是 **v1 的冻结合约**——P3 开工时从单一 IDL（Idol 思路）生成内核原型 + `berry-sys` 镜像 + `syscalls.h`，CI 用结构体布局断言 + bindgen 单向生成比对，消灭手写不同步（见 `架构综合纲领.md`）。

> **单源落地状态（2026-10）**：**常量层已单源化**——`tools/abi.toml` 是号/位/码/宽度的唯一事实源，`tools/gen_abi.py` 生成内核 `abi_gen.rs` + berry-sys `abi_gen.rs` + 本文档 §4 编号表与 §8.2 C 定义列（marker 块逐字节再生）；`just abi-check`（`--check` 产物比对）挂 build/check/smoke 前置，改源忘再生成即 FAIL。第 4 面产物 `tools/abi.syz`——syzkaller syscall 描述骨架（SEC-01 §4.5 件 25）：同由 `tools/abi.toml` 经 `gen_abi.py` 再生、`just abi-check` 逐字节守卫；骨架未过 syz-sysgen 编译验证，参数面为 ARM64 SVC x1..x6 全宽 int64 占位（abi.toml 无逐 syscall 参数表），待 §8.3 原型层（v2 挂账）收窄。宽度冻结由生成物两端的 `const _: () = assert!(size_of…)` 机器执法——「CI 结构体布局断言」的 v1 标量层，真 ABI 结构体出现即入册同源。**原型层（§8.3 `berry_*` 签名与 `.h`）仍手写双镜像——v2 挂账**；Plan B v0.5 的临时三方对账关卡 `abi_check.py` 随之退役（生成即一致，无需对账）。

### 8.0 冻结纪律：两层冻结（战略裁决 S8 落地）

> 判例：DOS 四个月拼装的接口被市场冻结成几代人的标准（进化史 14 号）；a.out 被推翻后遗骸支持拖了 27 年才删干净（进化史 13 号）；Linux 靠「对外零 ABI 承诺 + 内部无限重构自由」换得 35 年翻案能力（进化史 13/17 号）。ABI 纪律的核心是**分清哪一层是四十年合同、哪一层必须保持自由**。

| 层 | 范围 | 冻结时点 | 纪律 |
|----|------|----------|------|
| **对外层（四十年合同）** | `berry_*` 符名与签名、`#[repr(C)]` 布局、syscall 编号、错误码数值、rights 位义 | **首个外部消费者出现时**（G-eco 第三方样例或公开发布，先到者）——**已触发（2026-10，hexyl 0.17.0 经 berry-libc shim 全链跑通）** | 编号永不复用（废弃号留坑）；未知/未实现编号一律 `-ENOTSUP`（unknown-op，为 v2/v3 扩展留位，永不 panic）；加字段 = 新 syscall 或 `object_get_info` 新 topic，**不改旧结构**；保留位 v1 即预留：handle 代号位（§8.1）、rights 高位、`options` 高位、`x7` 寄存器 |
| **内部层（显式不稳定）** | 内核内部接口（含 `SchedClass` trait、内核内数据结构、crate 边界 API） | **不冻结**——显式声明「首个外部消费者前不稳定」 | 冻结没人用的接口只锁死自己的重构自由（Linux 反面教训）；消费者真实出现时按需逐条升格入对外层 |

- **镜像同步**：内核侧与 `user/berry-sys` 出同一合约源（IDL）生成 + CI 结构体布局断言兜底——手写两份迟早漂移。**常量层 2026-10 已落地**（`tools/abi.toml` 单源，见本节引言状态注）；原型层 v2。
- **预写反转触发器（决策 #14）**：若出现生态压力的**真实证据**（G-eco 第三方样例长期因「非 POSIX / 非 Linux」不可移植、且用户态薄库无解），重开「软件兼容」决策——**只许用户态兼容服务或 VM 内嵌真内核**（WSL2 判例），**内核 syscall 翻译层一票否决**（NT 子系统/翻译层六连败 + WSL1，进化史 14 号）。已录 `架构决策.md` 重议触发器表。两形态（用户态兼容服务 / VM 内嵌真内核）的展开见 `兼容子系统设计-v1.0.md` §0。

### 8.1 命名与表示决策（带取舍，越早定越好）

| 决策 | 取值 | 取舍 |
|------|------|------|
| 公开 ABI 前缀 | `berry_` | 类比 Zircon `zx_`；防污染用户态命名空间、Rust FFI 易区分。（若偏好 `berry_`/无前缀，全局替换即可，**现在改成本为零**） |
| handle 表示 | `uint32_t`（= 槽位号 + 代号 gen 子字段，决策 #28） | per-process 槽位号 + 单调代号；`0` = 非法。Zircon 同款；不用 seL4 的 64 位 cap 指针。**v1 预留代号位**（即便 DEAD 检测延后启用，避免破坏已发布 ABI） |
| rights 表示 | `uint64_t` 位掩码 | 12+ 位够用且留扩展 |
| 返回/状态 | `int32_t`（0 成功 / 负错误码） | posix-ish，跨 FFI 安全（无异常/panic） |
| 大块数据 | 经 VMO 或用户指针（内核 `copy_from/to_user` 校验） | 不在寄存器里传大缓冲 |
| 布局稳定性 | 跨边界结构 `#[repr(C)]` + 显式对齐 | ABI 一旦发布不破坏布局；加字段走新 syscall 或 `object_get_info` 的 topic |
| options/flags 语义 | 未知位**拒绝**（返回 `-EINVAL`） | 输入严格拒绝，演进走「新 flag + 能力发现」。「静默忽略」看着兼容性好，实则让日后启用该位前必须先清点全生态是否有人误传——等于永久放弃那个位 |
| `thread_create`/`process_create` options **intent 域** | **低 8 位 = `berry_intent` 值域**（P3 占位，ADR #42） | 值域而非独立位掩码：0x00–0x05 已定义、0x06..0x0F 保留、未知值 `-EINVAL`（与未知位纪律同构）。位 add-only 安全的前提 = 占位先于对外层冻结——首个外部消费者（G-eco——已于 2026-10 出现）触发冻结，先落缺省再改 0=UNSPECIFIED 是「值不变义变」的静默 ABI 破坏，比改值更糟 |
| 结构体版本化 | 尺寸进出（`in_size` / `out_size`） | v2 `object_get_info` 的 info 结构是首个尺寸敏感 ABI：读方容忍更大尺寸、写方未知尾部清零；缓冲不足返回 `-EINVAL` 并回写所需尺寸（Win32 `cbSize` / Linux size-in-out 同款惯例） |
| padding / 保留字段 | 显式命名 + 内核 copyout 前整体清零 | `#[repr(C)]` **不保证** padding 清零；垃圾 padding = 内核信息泄露（Linux 真实 CVE 先例）+ 破坏逐字节比较/哈希 |

> 32 位 handle 分配（决策 #28）：低位 = 槽位号，中位 = 代号 gen（**v1 预留**，槽位重用时单调递增，供 DEAD 检测，见 `能力模型设计-v1.0.md` §2），高位**可选**编码对象类型（调试器识别越类 handle，v1 可先不编码）。代号位**必须从 v1 预留**——否则日后加 gen 会破坏已发布的 handle ABI。

> **handle 0 立约（SEC-01 §4.5 件 6 前半——既有事实文档化，零代码改动）**：`0` 号 handle **永不有效**——handle 表槽 0 恒空（内核 `HandleTable` 首插惰性铺槽 0 为 Free、`alloc_slot` 永远跳过它取最低可用槽），boot 直插 handle 一律自槽 1 起（插序由 boot 期断言钉死——错值 boot 期炸响而非静默错 handle）；任何 syscall 传 `0` 恒 `-EBADF`（与坏 handle 同面，不另设错误码）。两端常量已单源在册：`BERRY_HANDLE_INVALID` / `INVALID_HANDLE` = 0（`abi.toml` `[types] invalid_handle`）。件 6 后半（能力拒面遥测：handle/rights/调用号落遥测环）挂账 kernel 解冻——落环改动面在 `kernel/src/syscall.rs`（兄弟 WIP 冻结中）；`telemetry.rs` 本身工作树无在途改动，落环钩子随件 6 后半同刀。

### 8.2 基础类型（`berry/types.h`）

```c
#include <stddef.h>
#include <stdint.h>

typedef uint32_t berry_handle_t;
typedef uint64_t berry_rights_t;
typedef int32_t  berry_status_t;   /* 0 = 成功 / 负 = -E* 错误码 */
typedef uint64_t berry_time_t;     /* 纳秒；单调钟 / 壁钟由 clock_id 选 */

#define BERRY_HANDLE_INVALID  ((berry_handle_t)0)

/* 平台 API level（VER-01 提案第 4 条：单调整数轨道——abi.toml [platform] 单源） */
/* @gen:platform-c begin */
#define BERRY_PLATFORM_LEVEL  1  /* 平台 API level（单调整数轨道：只增不减；不兼容 ABI 变更 +1；兼容新增不 +1） */
/* @gen:platform-c end */

/* 对象类型（handle 高位可选编码用；也供 get_info/object_signal 分派） */
enum berry_obj_type {
    BERRY_OBJ_PROCESS = 1, BERRY_OBJ_THREAD, BERRY_OBJ_VMO, BERRY_OBJ_VMAR,
    BERRY_OBJ_CHANNEL, BERRY_OBJ_EVENT, BERRY_OBJ_EVENTPAIR, BERRY_OBJ_INTERRUPT,
    BERRY_OBJ_RESOURCE, BERRY_OBJ_TIMER, BERRY_OBJ_JOB,
};

/* rights 位（对照 `能力模型设计-v1.0.md` §2） */
/* @gen:rights-c begin */
#define BERRY_RIGHT_READ         (1ULL << 0)
#define BERRY_RIGHT_WRITE        (1ULL << 1)
#define BERRY_RIGHT_EXECUTE      (1ULL << 2)
#define BERRY_RIGHT_MAP          (1ULL << 3)
#define BERRY_RIGHT_DUPLICATE    (1ULL << 4)
#define BERRY_RIGHT_TRANSFER     (1ULL << 5)
#define BERRY_RIGHT_INSPECT      (1ULL << 6)
#define BERRY_RIGHT_SIGNAL       (1ULL << 7)
#define BERRY_RIGHT_SEND         (1ULL << 8)
#define BERRY_RIGHT_RECV         (1ULL << 9)
#define BERRY_RIGHT_MANAGE       (1ULL << 10)
#define BERRY_RIGHT_SET_POLICY   (1ULL << 11)
#define BERRY_RIGHT_SAME_RIGHTS  (-1LL)        /* duplicate 时取全集的哨兵 */
/* @gen:rights-c end */

/* intent 调度档（ADR #42；thread/process options 低 8 位域；#[repr(C)] 随 P3 冻结） */
enum berry_intent {
    BERRY_INTENT_UNSPECIFIED      = 0x00, /* 未声明：不设限（XNU 式最高可用档），
                                            可被角色表/分类器定档（pledge 豁免） */
    BERRY_INTENT_LATENCY_CRITICAL = 0x01, /* 需 Job 级授权；timer slack=0 exact；AI 屏蔽 */
    BERRY_INTENT_INTERACTIVE      = 0x02,
    BERRY_INTENT_UTILITY          = 0x03, /* 推断缺省落点 */
    BERRY_INTENT_BACKGROUND       = 0x04, /* maintenance_eligible 门控 */
    BERRY_INTENT_MAINTENANCE      = 0x05, /* 编码冻结、v1 不启用 */
    /* 0x06..0x0F 保留：内核拒绝（-EINVAL） */
};

/* 错误码（posix-ish 负数；跨 FFI 不抛异常） */
/* @gen:errno-c begin */
#define BERRY_OK                 0
#define BERRY_ERR_BAD_HANDLE     (-9)    /* EBADF 等价：坏 handle / 类型不符 */
#define BERRY_ERR_DEAD           (-52)   /* 代号作废：对象/服务已死（旧代 handle），决策 #28 */
#define BERRY_ERR_INVALID_ARG    (-22)   /* EINVAL */
#define BERRY_ERR_E2BIG          (-7)    /* E2BIG：sched_attr size 超界且尾部非零 */
#define BERRY_ERR_NO_MEMORY      (-12)   /* ENOMEM */
#define BERRY_ERR_ACCESS_DENIED  (-13)   /* EACCES：权限位不足 */
#define BERRY_ERR_NOT_FOUND      (-2)    /* ENOENT */
#define BERRY_ERR_BAD_STATE      (-37)   /* 对象状态不对（未 start / 已关） */
#define BERRY_ERR_TIMEDOUT       (-110)  /* ETIMEDOUT */
#define BERRY_ERR_BUSY           (-16)   /* EBUSY：channel 满 / 资源占用 */
#define BERRY_ERR_AGAIN          (-11)   /* EAGAIN：非阻塞操作当下无货（channel_recv 空队，3-4b） */
#define BERRY_ERR_NOT_SUPPORTED  (-95)   /* ENOTSUP：阶段未实现 */
#define BERRY_ERR_OUT_OF_RANGE   (-34)   /* ERANGE：offset/len 越界 */
#define BERRY_ERR_FAULT          (-14)   /* EFAULT：用户指针界检失败（3-2 起 copy_from/to_user 执法） */
/* @gen:errno-c end */
```

### 8.3 v1 syscall 原型（`berry/syscalls.h`）

> 调用约定：ARM64 `SVC #0`，`x0`=syscall 号，`x1..x7`≤6 参，返回 `x0`。**用户态不直接写编号**，调这些 `berry_*`（`extern "C"` Rust 函数，`berry-sys` 提供，内部封 `svc`）；编号只在内核 dispatch 表里用。

```c
/* —— handle / 通用对象 —— */
berry_status_t berry_handle_close(berry_handle_t h);
berry_status_t berry_handle_duplicate(berry_handle_t h, berry_rights_t rights,
                                  berry_handle_t *out);            /* rights ⊆ 原 */
berry_status_t berry_handle_replace(berry_handle_t h, berry_handle_t replacement,
                                berry_handle_t *out);              /* 原子换槽 */
berry_status_t berry_object_wait_one(berry_handle_t h, uint64_t signals,
                                 berry_time_t deadline, uint64_t *observed);
                               /* 4-1 阻塞化：poll-first + 醒来重验；命中
                                  *observed=全满足集（非请求子集，Zircon 同形）；
                                  poll（deadline==0）未命中 -EAGAIN；deadline≠0
                                  （MONOTONIC 绝对时刻）未命中睡到点 -ETIMEDOUT；
                                  不需权利位（12 位 rights 表无 WAIT 位）；
                                  4-2 wait 面 = Event|Channel——Channel 信号 =
                                  内核派生 READABLE(1<<0)/WRITABLE(1<<1)，低 32
                                  位内核派生 + 高 32 位用户（Zircon 界，4-2 定）；
                                  Plan B v0.5 wait 面扩 Process——内核派生
                                  TERMINATED(1<<2)：退出后永久置位（单调不
                                  清，Zircon TASK_TERMINATED 口径），父进程
                                  轮询/阻塞等它 = reap 语义（回收链见
                                  berry-libc/berry-exec reap） */
berry_status_t berry_object_wait_many(const berry_handle_t *handles,
                                  const uint64_t *signals, size_t n,
                                  berry_time_t deadline,
                                  size_t *idx, uint64_t *observed);
                               /* 4-2b 落地：等 n∈[1,16] 对象任一命中——*idx=入参
                                  序最前命中项 + *observed=该对象全满足集；poll
                                  （deadline==0）未命中 -EAGAIN / 到点 -ETIMEDOUT
                                  （同 wait_one 口径）；睡眠挂 WAIT_ANY 哨兵
                                  （berry_sched::WAIT_ANY——任何对象的唤醒都命中，
                                  醒来重验兜底）；数组内重复 handle 合法（各项独立
                                  钉住）；坏 handle 首错透传 -EBADF */
berry_status_t berry_object_signal(berry_handle_t h, uint64_t clear, uint64_t set);
                               /* signals=(s&~clear)|set；门控 RIGHT_SIGNAL；
                                  仅 Event（thread/process 信号面随后续步）；
                                  4-2 位空间：clear/set 须 ⊆ 高 32 位用户位
                                  （SIGNAL_USER_MASK=0xFFFF_FFFF_0000_0000），
                                  低 32 位内核派生保留 → -EINVAL（检在 get_raw
                                  后——坏 handle/类型仍 -EBADF 优先） */

/* —— VMO / Vmar —— */
berry_status_t berry_vmo_create(uint64_t size, uint32_t options, berry_handle_t *out);
                               /* 合法位三位：bit0 = VMO_OPT_DEMAND（按需后备，
                                  附加授 SET_POLICY）、bit1 = VMO_OPT_CONTIGUOUS
                                  （创建即取物理连续整块并全页提交）、bit2 =
                                  VMO_OPT_PINNED（钉死，禁 decommit）；DEMAND 与
                                  bit1、bit2 任一同时置位 → -EINVAL，三位之外的位
                                  → -EINVAL（options 寄存器全宽 u64 执法，含高
                                  32 位；本原型 u32 镜像零扩展恒合法）；默认授
                                  READ|WRITE|MAP|DUPLICATE|TRANSFER；size ∈ (0, 128MiB]
                                  （VMO_MAX_SIZE），size 为 0 → -EINVAL，超限
                                  -ENOMEM（no-panic 防线） */
berry_status_t berry_vmo_commit(berry_handle_t vmo, uint64_t offset, uint64_t len);
berry_status_t berry_vmo_decommit(berry_handle_t vmo, uint64_t offset, uint64_t len);
                               /* 映射中页 -EBUSY（悬空 PTE 防线，先 unmap） */
berry_status_t berry_vmo_read (berry_handle_t vmo, void *buf,
                           uint64_t offset, size_t len);
                               /* 内核中介读。门控 READ。前置只验用户缓冲
                                  可访问（不过 → -EFAULT），不预验整段：按 256
                                  字节分块逐门——MMIO 窗口 VMO → -ENOTSUP、
                                  越界 → -ERANGE(-34)、页未提交 →
                                  -EBADSTATE(-37)；中段失败时用户缓冲已被
                                  部分填充，无整段原子性——vmo_write 的整段
                                  原子不适用于本号 */
berry_status_t berry_vmo_write(berry_handle_t vmo, const void *buf,
                           uint64_t offset, size_t len);
                               /* 内核中介写。门控 WRITE。整段原子：分块前
                                  整段过一次门（MMIO、界、提交态——判序单源
                                  同逐块门），任一不过即返首错、零字节写入
                                  ——MMIO 窗口 VMO → -ENOTSUP、越界 →
                                  -ERANGE(-34)、页未提交 → -EBADSTATE(-37)。
                                  首错次序：用户缓冲不可访问 -EFAULT → 句柄
                                  与权利 → 整段预门（越尾与未提交并存时界先
                                  于提交态，即 -34）→ 按 256 字节分块拷贝；
                                  len == 0 恒返 0（空段零门） */
berry_status_t berry_vmo_get_size(berry_handle_t vmo, uint64_t *out);
                               /* G-eco（0x1A）：仅类型门控（need=0——size 是
                                  对象几何非内容）；返回页对齐容量（create 即
                                  取整——末页尾零是 padding） */
berry_status_t berry_vmo_get_phys(berry_handle_t vmo, uint64_t offset, uint64_t *pa);
                               /* P6 A-3（0x1B）：查字节物理地址（*pa = 所在页
                                  后备 PA + 页内偏移，字节精确）；offset ∈
                                  [0, size) 否则 -EOVERANGE(-34)，该页未
                                  commit（匿名 VMO）→ -EBADSTATE(-37)（MMIO
                                  窗口无 commit 概念恒可查）；门控 RIGHT_READ
                                  （get_size 仍是仅类型门控 need=0）；DMA 描述
                                  符地址的用户态来源（vblk virtqueue）。
                                  **v1 披露面注记**：板上无 IOMMU = 已授 MMIO
                                  窗口的设备本可 DMA 全内存，本号不新增攻击
                                  面；IOMMU/SMMU 随 v2 收口（`安全与硬件隔离
                                  设计.md`） */
berry_status_t berry_vmar_map(berry_handle_t vmar, uint32_t options,
                          berry_handle_t vmo, uint64_t vmo_offset,
                          uintptr_t *vaddr, size_t len, berry_rights_t rights);
                               /* options 恒 0——berry-sys 封装折叠为内核 6 参形态
                                  （x1..x6：vmar/vmo/vmo_offset/*vaddr/len/rights），
                                  非 0 在封装层拒 -ENOTSUP。rights 两档（2026-11-29
                                  起加只读档）：恰为 READ|WRITE 是可写映射，恰为
                                  READ 是只读映射（同一 VMO 映进多个进程、物理页
                                  一份，子进程写不了——共享的只读资产用）；越出这
                                  两位的位 → -EINVAL，缺 READ → -ENOTSUP。门控：
                                  vmar 需 MAP，vmo 需 MAP|READ、可写映射另需 WRITE。
                                  demand VMO 只收可写映射（READ → -ENOTSUP，零副
                                  作用）。*vaddr 入出参：进 = 请求 VA
                                  （须显式、页对齐），出 = 实际映射基 VA。VA 未
                                  页对齐 → -EINVAL；越出 Vmar 管辖界 →
                                  -ERANGE(-34)；撞已映射区间或子预留 → -EINVAL。
                                  VMO 侧两路同律：写页表项前先做
                                  vmo_offset.checked_add(len) 界检，加法溢出
                                  或越出 VMO 容量 → -ERANGE(-34) 且零副作用；
                                  eager 路界内页未提交才拒 -EBADSTATE(-37)；
                                  eager 路建中间表无帧 → -ENOMEM（已填叶
                                  回滚，零残留）；所属表树已死（根 Vmar 已
                                  销毁而本 Vmar 句柄仍活）→ -EBADSTATE(-37)、
                                  零副作用——unmap/protect/allocate 同律
                                  （内存管理设计 §3 页表帧回收） */
berry_status_t berry_vmar_unmap(berry_handle_t vmar, uintptr_t vaddr, size_t len);
                               /* 页防线：请求区间与 vDSO 数据页
                                  [VDSO_VA, VDSO_VA + 4096) 相交即拒
                                  -EINVAL——任何 Vmar 句柄同律，len == 0 不拒，
                                  vaddr + len 回绕视为相交 */
berry_status_t berry_vmar_protect(berry_handle_t vmar, berry_rights_t rights,
                              uintptr_t vaddr, size_t len);
                               /* 页防线同 unmap：请求区间与 vDSO 数据页
                                  [VDSO_VA, VDSO_VA + 4096) 相交即拒 -EINVAL。
                                  rights 两档同 map（READ|WRITE 设可写、READ 设
                                  只读；外位 -EINVAL、缺 READ -ENOTSUP）。只降
                                  不升（2026-11-29 起）：区间当前是只读时请求
                                  READ|WRITE → -EACCES(-13)——生来可写、降到只读
                                  之后同样升不回去。门控 vmar 需 MANAGE */
berry_status_t berry_vmar_allocate(berry_handle_t vmar, uint32_t options,
                               uintptr_t *vaddr, size_t len,
                               berry_handle_t *child);
                               /* options 须 0（非 0 → -EINVAL）。门控：vmar
                                  MANAGE。*vaddr 入出参：进 = 请求基 VA（页对齐、
                                  显式），出 = 实际基 = 请求值。len 未页对齐 →
                                  -EINVAL；越出父 Vmar 管辖界 → -ERANGE(-34)；撞
                                  父表既有映射或预留 → -EINVAL。子 Vmar 共享父的
                                  表根与 ASID，入表权利 = 父 handle 权利全集（派生
                                  只紧不松，调用方按需 duplicate 收紧）。预留不可
                                  逆：父表登记的占位不随子 Vmar 关闭而移除，父
                                  该段 VA 此后不能再 map/allocate */

/* —— 进程 / 线程 —— */
/* 3-3 修正（发布前，v1 落地实测）：加 root Vmar 第二出参（Zircon
   zx_process_create 同形）——父进程必须拿到子地址空间根才能映代码/栈，
   单出参 *out 时子进程无法被装配。job v1 恒 0（Job 对象 v2）。 */
berry_status_t berry_process_create(berry_handle_t job, uint32_t options,
                                berry_handle_t *process, berry_handle_t *vmar);
berry_status_t berry_process_start(berry_handle_t process, berry_handle_t thread,
                               uintptr_t entry, uintptr_t sp,
                               berry_handle_t bootstrap,
                               const uint64_t *tls_desc);  /* 3-4a 转正：非 0 时从
                               调用者表 take 出该 handle、insert 进子进程表——
                               子入口 x0 = 子表内新 handle 值（Zircon zx_process_start
                               同形）；非零 bootstrap 句柄须持 RIGHT_TRANSFER，
                               缺则 -EACCES(-13)，死值仍 -EBADF(-9)；迁移后
                               调用者原值立即作废（-EBADF）。tls_desc（appspawn TLS
                               寄存器协议刀 2026-11-22，add-only）：null 或指向
                               四 u64 TLS 描述符（vaddr/filesz/memsz/align——
                               装载侧从 ELF 首 PT_TLS 单源解析），内核界检拷入
                               后经子入口 x2..x5 递 crt0 装配 TLS；filesz==0&&
                               memsz==0 或 null = 无 TLS 哨兵；坏指针 -EINVAL、
                               vaddr ≥ USER_VA_END -EINVAL。子入口寄存器口径：
                               x6..x18、x27..x29 与 x30 入口为零；x19..x26 是
                               弹床参向量（入口 VA、arg、SP0、arg1、TLS 四元组），
                               原样带进 EL0，不含内核地址；SPSR_EL1 写零
                               （EL0t、DAIF 全解蔽） */
berry_status_t berry_process_exit(int code);                    /* Plan B v0.5
                               已实现：真退出（不返）——内核经任务退出钩子
                               置 Process Exited + 唤醒 TERMINATED 等待者 +
                               drain 子进程 handle 表（能力随退出回收）；
                               fault 杀走同一退出钩子——统一退出路径：被故障
                               杀的线程以负故障码 -EFAULT(-14) 退出，它是
                               末线程时进程退出码即 -14；
                               EL1 无钉住 Process 的调用者 = 任务体级退出 */
berry_status_t berry_process_get_exit_code(berry_handle_t process, int32_t *code);
                               /* P5（0x3A）：bsh `&&` / `$?` 的真码源；
                                  need=0 仅类型门控；state != Exited →
                                  -EAGAIN（poll 语义——先 wait TERMINATED
                                  再查）；出参 i32 4B（宽度跟 ABI 类型走）。
                                  fault 杀返负故障码：末线程被故障杀时读回
                                  -EFAULT(-14)，与非负的正常退出码区分 */
berry_status_t berry_process_terminate(berry_handle_t process, int32_t code);
                               /* C-4b（0x3B）：外部终止（kill/Ctrl-C 的内核
                                  原语）。门控 Process MANAGE；自杀 →
                                  -EBADSTATE（退自己走 process_exit）；已退 →
                                  -EBADSTATE；code 落为该进程退出码（父侧
                                  wait TERMINATED + get_exit_code 收割同
                                  process_exit 面）；目标收口 = 同一退出钩子
                                  （不开第二退出面），任务摘队入 REAPQ */
berry_status_t berry_thread_create(berry_handle_t process, uint32_t options,
                               berry_handle_t *out);        /* 未启动描述；入口/sp
                               随 process_start（首线程启动路径，Zircon 同形）；
                               options 低 8 位 = berry_intent（ADR #42，P3 占位，
                               未知值 -EINVAL；0x00=UNSPECIFIED 不设限） */
berry_status_t berry_thread_start(berry_handle_t thread, uintptr_t entry,
                               uintptr_t sp, uintptr_t arg);
                               /* T-1 修正（实现落地）：加 entry/sp/arg 三参
                                  ——单参形态是 v1 未实现占位；Zircon
                                  zx_thread_start 同形。门控 Thread MANAGE；
                                  所属 Process 须已 start 且 Alive（否则
                                  -EBADSTATE——首线程必须经 process_start）；
                                  arg 落新线程 x0（与首线程 bootstrap 对称
                                  ——pthread 层递 (fn, arg) 的载体）；线程入口
                                  不得返回（返回 = fault 杀兜底） */
berry_status_t berry_thread_exit(void);                         /* Plan B v0.5
                               已实现：v1 单线程 ⇒ 等价 process_exit(0)
                               （Zircon last-thread 语义，多线程留 v2） */
berry_status_t berry_thread_sleep(berry_time_t deadline);     /* nanosleep 等价 */

/* —— IPC / event —— */
berry_status_t berry_channel_create(uint32_t options,
                                    berry_handle_t *out0, berry_handle_t *out1);
                               /* 4-3c 起 options 首参（event_create 同形）：
                                  bit0 = CHAN_OPT_NO_INTENT——opt-out 通道，
                                  置位端 recv 不结算 msg_intent（QNX
                                  _NTO_CHF_FIXED_PRIORITY 等价，IPC设计 §2.1）；
                                  其余位保留，非 0 拒 -EINVAL；
                                  一次建一对端点，两端均授 SEND|RECV|DUPLICATE；
                                  出参先置 0 再写新值（create 种子约定） */
berry_status_t berry_channel_send(berry_handle_t ch,
                              const void *bytes, size_t nbytes,
                              const berry_handle_t *handles, size_t nhandles);
                               /* v1 非阻塞：消息压对端队列（深度 8），满 → -EBUSY；
                                  nbytes ≤ 256 / nhandles ≤ 8（T-1：4→6；A2-3：
                                  6→8——bsh arm 三 extras（rootfs/fs/netd 端）
                                  + base 2 + 自描述对 2 = env 块 7 位，首跑实抓
                                  nhandles=7 越 6 限 send -EINVAL → spawn 链自陷；
                                  extras 随后 [4..]），与 kernel `CHAN_HND_MAX`
                                  同源；超 → -EINVAL）；
                                  随行 handle 逐个迁出调用者表（原值立即 -EBADF）、
                                  令牌随消息挂起——接收方 recv 时落入它的表；
                                  数组内重复 handle 值 → -EINVAL（原子性预检）；
                                  任一步失败 = 调用者表零变化；
                                  对端端点终局态（DEAD）→ -EBADSTATE（判读先于
                                  满检：消息不入队、随行 handle 不迁出）——发送方
                                  处置纪律见 IPC设计 §2 */
berry_status_t berry_channel_recv(berry_handle_t ch,
                              void *bytes, size_t *nbytes,
                              berry_handle_t *handles, size_t *nhandles);
                               /* v1 非阻塞：弹本端队首，空 → -EAGAIN（等待排队
                                  留 P4 object_wait）；*nbytes/*nhandles in-out：
                                  进 = 容量、出 = 实际值，容量不足 → -EINVAL 且
                                  消息保原样；随行令牌入调用者表、新值写 handles
                                  数组；失败全程回滚（表 + 队列复原） */
berry_status_t berry_event_create(uint32_t options, berry_handle_t *out);
                               /* 3-4c v1：options 须 0（非 0 -EINVAL）；
                                  授 SIGNAL|DUPLICATE；出生信号全零 */

/* —— 时间 —— */
berry_status_t berry_clock_read(uint32_t clock_id, berry_time_t *out);
```

**v1 计数 = 49**（handle/object 6 + VMO/Vmar 12（含 0x1C `vmo_cache_op`，F0-4——非一致性 DMA 数据缓存维护，RIGHT_READ/WRITE 门控；0x1A `vmo_get_size`，G-eco；0x1B `vmo_get_phys`，P6）+ 进程线程 9（含 0x3A `process_get_exit_code`，P5；0x3B `process_terminate`，C-4b）+ 安全隔离 1（0x44 `process_pledge`，API 1 防绕过底座 add-only——进程系统调用位图单调收紧与 EL0 `svc` 跳板区间不可逆锁定）+ channel/event 5（含 0x57 `channel_recv_n`，W3-Q97 机会五 add-only——排空式批量 recv，k ≤ 16 槽距 304B 定长）+ clock/timer 2（0x61 `clock_read`；0x63 `timer_set`，CP-11 Wave 2CJ——`zx_timer_set` 形三元组 `(deadline_ns, slack_ns, slack_policy)`，v1 单形 LATE-only，零 handle）+ pager 3（0x21 `pager_supply_pages`，G4-2 v2 号激活——阻塞收货首形，demand VMO 供给；0x23 `pager_supply_mapped`，G4-4 门 C 裁 A add-only——delta 恒等选源，X-3b 挂派发已实现；0x24 `pager_supply_mapped_table`，X-6 刀① add-only——`PagerWindow{dv,sv,delta}` 16B×N=32 表批 count-wins 多窗一次收货）+ 安全/证明与随机源 2（0x85 `berry_attest`，SEC-01 件 11——在册未实现恒 `-ENOTSUP`；0x89 `cprng_draw`，Wave 0 W0-8c add-only——ChaCha20 CSPRNG 随机抽取，上限 4096B）+ 信号 2（0x86 `signal_send` / 0x87 `signal_take`，A7-4 门 C 裁定 A add-only——已实现）+ 电源 3（0x88 `power_off`，桌面UX刀D add-only——PSCI SYSTEM_OFF 经 HVC，`off_supported` probe 缓存门，v1 无门控随 I3 正规化；0x65 `power_cap_commit`，CP-10 PM governor 写面首刀 add-only——PM 服务把聚合后的最终频率帽写进内核 DVFS 聚合器 `CAP_SRC_PM` 槽，门控 Process `RIGHT_MANAGE`；0x66 `power_uclamp_commit`，CP-10 PM governor 剩余件 add-only——PM 服务把全局 UClamp 下限写进内核调度器，门控 Process `RIGHT_MANAGE`）+ 调度遥测 1（0x40 `sched_util_snapshot`，CP-08 util 通道首环 add-only——per-CPU util EWMA 快照 pull 读，OQ-8 通道形态首裁快照先行、共享环随 CP-10 叠加）+ cbox 1（0x42 `cbox_drain`，cbox 刀1 add-only——黑匣子崩溃记录排液口，12B 头+104B/条 seq 升序全量快照，跨根并回）+ 开机进度 1（0x43 `boot_event`，开机双模式 add-only——开机事件环投递与角色授予，投递门 = 进程 `boot_role`、授予门 = 创建者身份：Thread 句柄 `RIGHT_SET_POLICY` 或 Process 句柄 `RIGHT_MANAGE`）+ 进程资源账 1（0x64 `process_stats`，CP-14 stats 查询面 v1 add-only——按进程聚合的运行账快照 56B `ProcessStatsV1`，门控 Process `RIGHT_MANAGE`））——已实现号（数见 `tools/abi.toml` `[meta]` `implemented`）已逐刀 add-only 扩出「~26」预算带（0x35/0x1A/0x1B/0x3A/0x3B/0x86/0x87/0x21/0x23/0x24/0x88/0x89/0x40/0x42/0x43/0x44/0x57/0x63/0x64/0x65/0x66），余者为在册未实现预留位。`object_get_info / futex / timer_create / 设备 / namespace` 留到 v2/v3（pager 三号已入 v1；0x22 `pager_op_range` 仍 v3）。

> **原型层挂账——§8.3 与 §8.4 未盖的已实现号**：下列号在 `tools/abi.toml` 在册、`implemented` 为真且已挂内核派发，但本节与 §8.4 没有手写原型：0x1C `vmo_cache_op`、0x21 `pager_supply_pages`、0x23 `pager_supply_mapped`、0x24 `pager_supply_mapped_table`、0x3C `sched_setattr`、0x3D `sched_getattr`、0x3E `process_suspend`、0x3F `thread_yield`、0x40 `sched_util_snapshot`、0x42 `cbox_drain`、0x43 `boot_event`、0x44 `process_pledge`、0x57 `channel_recv_n`、0x83 `policy_bind`、0x84 `telemetry_open`、0x86 `signal_send`、0x87 `signal_take`、0x88 `power_off`。这批号的现役签名以 `user/berry-sys/src/lib.rs` 的 `berry_*` 封装为权威（0x83 对应 `berry_policy_bind` 与 `berry_policy_status`，0x84 对应五个 `berry_telemetry_*_snapshot`）；原型层的单源生成是 §8 引言的 v2 挂账。

### 8.4 Rust FFI 镜像（`user/berry-sys`，raw 绑定）

raw FFI 只暴露 `extern "C"` + 裸类型，**绝不 panic**；上层 `berry` crate 把 `berry_status_t` 包成 `Result<(), Status>`。

```rust
#![no_std]
// 常量层（NR/RIGHT/SIGNAL/ERR/CLOCK/宽度断言）不在本列表——`src/abi_gen.rs`
// 由 tools/abi.toml 单源生成（见 §8 引言状态注），经 `pub use` 转发。

pub type Handle = u32;
pub type Rights = u64;
pub type Status = i32;   // 0 = Ok, 负 = 错误码
pub type Time   = u64;

extern "C" {
    pub fn berry_handle_close(h: Handle) -> Status;
    pub fn berry_handle_duplicate(h: Handle, rights: Rights, out: *mut Handle) -> Status;
    pub fn berry_handle_replace(h: Handle, replacement: Handle, out: *mut Handle) -> Status;
    pub fn berry_object_wait_one(h: Handle, signals: u64, deadline: Time,
                               observed: *mut u64) -> Status;
    pub fn berry_object_wait_many(handles: *const Handle, signals: *const u64, n: usize,
                                deadline: Time, idx: *mut usize, observed: *mut u64) -> Status;
    pub fn berry_object_signal(h: Handle, clear: u64, set: u64) -> Status;

    pub fn berry_vmo_create(size: u64, options: u32, out: *mut Handle) -> Status;
    pub fn berry_vmo_commit(vmo: Handle, offset: u64, len: u64) -> Status;
    pub fn berry_vmo_decommit(vmo: Handle, offset: u64, len: u64) -> Status;
    pub fn berry_vmo_read(vmo: Handle, buf: *mut u8, offset: u64, len: usize) -> Status;
    pub fn berry_vmo_write(vmo: Handle, buf: *const u8, offset: u64, len: usize) -> Status;
    pub fn berry_vmo_get_size(vmo: Handle, out: *mut u64) -> Status;
    pub fn berry_vmo_get_phys(vmo: Handle, offset: u64, pa: *mut u64) -> Status;
    pub fn berry_vmar_map(vmar: Handle, options: u32, vmo: Handle, vmo_offset: u64,
                        vaddr: *mut usize, len: usize, rights: Rights) -> Status;
    pub fn berry_vmar_unmap(vmar: Handle, vaddr: usize, len: usize) -> Status;
    pub fn berry_vmar_protect(vmar: Handle, rights: Rights, vaddr: usize, len: usize) -> Status;
    pub fn berry_vmar_allocate(vmar: Handle, options: u32, vaddr: *mut usize, len: usize,
                             child: *mut Handle) -> Status;

    pub fn berry_process_create(job: Handle, options: u32,
                              process: *mut Handle, vmar: *mut Handle) -> Status;
    pub fn berry_process_start(process: Handle, thread: Handle, entry: usize, sp: usize,
                             bootstrap: Handle) -> Status;
    pub fn berry_process_exit(code: i32) -> ! ;
    pub fn berry_process_get_exit_code(process: Handle, code: *mut i32) -> Status;
    pub fn berry_thread_create(process: Handle, options: u32, out: *mut Handle) -> Status;
    pub fn berry_thread_start(thread: Handle, entry: usize, sp: usize, arg: usize) -> Status;
    pub fn berry_thread_exit() -> ! ;
    pub fn berry_thread_sleep(deadline: Time) -> Status;

    pub fn berry_channel_create(options: u32, out0: *mut Handle, out1: *mut Handle) -> Status;
    pub fn berry_channel_send(ch: Handle, bytes: *const u8, nbytes: usize,
                            handles: *const Handle, nhandles: usize) -> Status;
    pub fn berry_channel_recv(ch: Handle, bytes: *mut u8, nbytes: *mut usize,
                            handles: *mut Handle, nhandles: *mut usize) -> Status;
    pub fn berry_event_create(options: u32, out: *mut Handle) -> Status;

    pub fn berry_clock_read(clock_id: u32, out: *mut Time) -> Status;

    // 0x84 telemetry_open 五档读口（op=0 至 op=4）；记录形状单源 berry-telface
    pub fn berry_telemetry_klog_snapshot(buf: *mut u8, len: usize) -> Status;
    pub fn berry_telemetry_memstat_snapshot(out: *mut MemstatRec) -> Status;
    pub fn berry_telemetry_rings_snapshot(buf: *mut u8, len: usize) -> Status;
    pub fn berry_telemetry_wsrc_snapshot(buf: *mut u8, len: usize) -> Status;
    pub fn berry_telemetry_procstat_snapshot(buf: *mut u8, len: usize) -> Status;
}
```

约定（同 `AGENTS.md` C-ABI 速览 / `docs/规则/03-系统调用.md`）：
- Rust 侧**不持有跨边界的引用生命周期假设**，缓冲一律 `*mut u8`/`usize`（拥有/复制语义）。
- 改任何签名 = **同时**改合约源（Rust `#[repr(C)]` 定义）与镜像；CI 用结构体布局断言 + bindgen 单向生成 `.h` 后比对（两端 `#[repr(C)]` 保证布局一致）。
- `process_exit` / `thread_exit` 标 `-> !`（不返回），Rust 侧据此消除后续代码不可达警告。
- **未知 syscall 号 = `-ENOTSUP`（`BERRY_ERR_NOT_SUPPORTED`），派发器永不 panic**——v1 内核遇到 v2/v3 号段即此行为，属成文承诺（syscall 边界无 panic 纪律的派发器侧落点）。
- 所有 `options`/flags 参数：内核**拒绝未知位**；已知位的语义只增不改（见 §8.1 表）。
- 内核填任何跨边界结构体前整体清零（含 padding），`copy_to_user` 不携带内核栈残留。
- 遥测读口五件（`berry_telemetry_*`，`0x84 telemetry_open` op=0 至 op=4）的 op 常量与记录形状单源在 berry-telface，`MemstatRec` 等出参类型由 berry-sys 自 berry-telface 转发；定义见 [可观测性设计](可观测性设计-v1.3.md)。

### 8.5 ABI 稳定性行政策（何时冻结、冻结什么、冻结后怎么改）

**分界线只有一条：有没有「你不控制、不会重编译」的二进制依赖它。**

| 阶段 | 状态 | 规则 |
|------|------|------|
| G-eco 前（时相已过，2026-10 翻页） | **已进入 FROZEN(v1)** | 对外层冻结触发条件已满足：hexyl 0.17.0 上游逐字未动经 berry-libc shim 全链跑通 = §8.0 定义的 G-eco 第三方样例；G2 条件（首个用户进程 2b-4 + berry-sys 发布给内核外程序 G-eco-0）亦已达成——此后 add-only |
| G2（首个用户进程 + `berry-sys` 首次发布给内核外程序，已达成） | **FROZEN(v1)** | 冻结范围见下，此后 add-only |
| 之后所有版本 | FROZEN 累积 | 只增不改；deprecated 条目保留不删 |

**冻结的是形状**：syscall 编号与段分配、寄存器约定（`x0`=号 / `x1..x7`=参 / 返回 `x0`）、基础类型宽度（handle u32 / rights u64 / status i32 / time u64 纳秒）、错误码**数值**、跨边界结构体布局。

**不冻结的是语义外围**：§6 POSIX 映射表（API 层，随便改）、错误码文字描述、行为细节——**bug 修复 / 性能改进 / 时序变化不算破坏 ABI**（承诺的是「二进制能继续跑」，不是「行为一字不差」，Linux 同款口径）。

冻结后的修改流程：

1. 改 ABI = **新增**（新号 / 新 flag / 新 topic / 尺寸更大的结构体版本），PR 注明 `abi: add-only`；
2. 禁止：重排编号、复用已发布号、改字段含义或偏移、挪错误码数值；
3. 执法靠 CI：布局断言 + bindgen 单向生成比对——**在 CI 挂，不在用户设备上挂**；
4. 想推翻设计 = 发新号并行（`xxx` → `xxx2`，Linux `clone`→`clone3` 同款），旧的进 deprecated 清单但永不删除（Zircon 200/201 合并退出快路径即「性能优化=新增号而非改旧语义」的先例）。

> 一句话：**承诺给二进制的，永远别动；讲给源码听的，随便改。**

### 8.6 vDSO 数据页（`clock_read` MONOTONIC 快路径）

`berry_clock_read(clock_id, out)` 在 `clock_id == CLOCK_MONOTONIC` 时不陷 SVC：读内核映入本地址空间的只读数据页、EL0 直读计数器、页内参数换算。布局与换算式单源是 `user/berry-vdsoface/src/lib.rs`；内核装配半是 `kernel/src/vdso.rs`，用户态消费半是 `user/berry-sys/src/lib.rs` 的 `berry_clock_read`。

- **固定虚拟地址**：`VDSO_VA` = 0x4800_0000，单页（`VDSO_PAGE` = 4096），落在映像带顶与 mmap 窗之间的大空档。
- **布局**（小端 u64 域）：`+0x00` magic = 0x4252_5644_4f53_3130（ASCII `BRVDSO10`，布局 v1.0）；`+0x08` freq = `CNTFRQ_EL0` 快照（Hz）；`+0x10` seq = 版本序，v1 恒 0；`+0x18` 起保留，零填充。
- **版本序列的预留**：页内容 boot 一次写定、终生不变（无 REALTIME epoch），v1 不读 `seq`；`seq` 域留给 REALTIME 的 seqlock 扩展，布局常量与 magic/版本域只可追加。
- **EL0 直读计数器的门**：`CNTKCTL_EL1.EL0VCTEN` 由 `arch/aarch64/src/timer.rs` `init` 置 1（`EL0PTEN` 不开），EL0 才能执行 `mrs cntvct_el0`；该位复位态为 0，未开时 EL0 直读即陷阱。
- **换算与回落**：`ticks_to_ns` = `(ticks / freq) * 1_000_000_000 + ((ticks % freq) * 1_000_000_000) / freq`，与内核 `sys_clock_read` 同式。页头 magic 不符或 `freq` 为 0 → 回落 syscall；`clock_id` 非 MONOTONIC（REALTIME 的 epoch 注入面）不走数据页，恒走 syscall。
- **装配**：boot 期 `vdso::init` 建全局单页 VMO（先于 ktest 与首个用户地址空间装配）；每个地址空间装配时以 `Perm::UserRo` 把同一 VMO 映到 `VDSO_VA`。`sys_process_create` 路径在调用方拿到 root Vmar 之前完成映射，调用方无从占位；映射失败返 -ENOMEM（帧或堆耗尽），尚未入表的 root Vmar 随之销毁、ASID 归还。内核模板 `UserProcess::build` 路径是 boot/ktest 可信语境，失败即 panic。
- **装配之后**：该页在 root Vmar 里是普通 `Mapped` 区间——同址 `vmar_map`/`vmar_allocate` 撞重叠拒 -EINVAL。`vmar_unmap` 与 `vmar_protect` 设页防线：请求区间与 `[VDSO_VA, VDSO_VA + 4096)` 相交即拒 -EINVAL，不要求精确命中，任何 Vmar 句柄适用；判定在系统调用层入口、先于句柄查表（谓词单源 `berry_vdsoface::range_hits_vdso`），`len == 0` 不拒，`vaddr + len` 回绕视为相交；`Vmar::unmap` 与 `Vmar::protect` 的直调路径不设此防线。用户态与内核同镜像组装，「新用户态跑旧内核」（页未映射）不在支持面，直读即缺页。
- **与挂起偏移的关系**：数据页现役没有挂起偏移字段——EL0 快路径读到的就是硬件计数器域，与内核 `sys_clock_read` 同域（现役内核不记挂起时长）。目标态由 [hal 总体设计](../.agents/plans/hal/design.md) 第一节 `ArchTimer` 条「挂起原语」定：页内追加挂起偏移字段与版本序列，挂起恢复路径在 `ArchTimer::resume` 返回后更新，EL0 换算按版本序列取一致快照并减去该偏移；该字段尚未入上列布局，随挂起刀落码时在本节追加登记。

## 9. 参照

- 中等 ABI + 对象/handle + 编号风格：Zircon `zx_` 系（我们会精简，且用 `object_*` 合并）。
- 能力检查首参、编号紧凑：seL4（思路）。
