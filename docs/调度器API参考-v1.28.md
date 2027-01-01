# 调度器 API 参考

> 版本：v1.28.24（增量）：设备树启动、GIC 亲和路由、SMT 与 OPP 发布、x86 协作执行器。
>
> 上版：v1.28.23（增量说明，历史计数不作本版统计）。新增异构分片、受权 PM 时钟域快照及用户态动效上限，见下方「异构控制面」。
>
> 上版：v1.28.22（2026-12-09，原地追记不升版）：Wave 2DF CP-14 超支可观测首刀——`stats.rs` +1 pub fn（`band_overruns`〔per-band 预算首越线累计读出口——`SCHED` 行 `ovr=` 消费面；全局单账，越线是带级事件非热路径〕）；合计 298→299，全 safe 非 const。
>
> v1.28.21（2026-12-09，原地追记不升版）：Wave 2DC CP-13 band 位写路——`policy.rs` +1 pub fn（`bind_band_gen`〔合并式换装：活跃快照整份拷贝 + 逐键改 band——既有键保 weight/EPP/placement、缺席键 band-only 插入；`0x83 op=9 BAND_COMMIT` 的写侧底座〕）＋ `apply` 签名扩 `rq: Option<&Runqueue>` 参（band 覆盖位在环改档经 `Runqueue::density_reclass` 重登密度账本——计数不动）＋ `task.rs` 新增 `Task.band_hint` 字段（字段非 fn 不计）；合计 297→298，全 safe 非 const。
>
> v1.28.20（2026-12-09，原地追记不升版）：Wave 2DB CP-13 per-thread 策略键——`task.rs` 新增 `Task.thread_policy_key: u64`（0 = 未分配；非 0 = 线程出生单调序号 1,2,3…；字段非 fn 不计）＋ `sched.rs` `try_prepare_user` 在 `thread_key != 0` 时 `fetch_add` 发号；`effective_policy_key` 优先消费 `thread_policy_key`（用户线程的策略粒度从进程级升线程级），其次 `policy_key`，最后 `proc_tag`；`current_policy_key()` / `0x83 STATUS self_key` 透传新键；合计 297 不变，全 safe 非 const。
>
> v1.28.19（2026-12-09，原地追记不升版）：Wave 2CZ CP-10 uclamp 内核写通道——`class.rs` +2 pub fn（`set_uclamp_floor` / `uclamp_floor`〔全局 UClamp 下限——0x66 `power_uclamp_commit` 的内核侧落点；不破 per-task `uclamp_max` 钳位〕）；合计 295→297，全 safe 非 const。
>
> v1.28.18（2026-12-09，原地追记不升版）：Wave 2CW CP-19 reserved_cpu——`sched.rs` +3 pub fn（`set_reserved_cpu` / `reserved_cpu` / `topo_reserved_mask`〔bootparams 第五键的内核侧落点与保留核位图读出口〕）＋ `runqueue.rs` `Topo` +3 pub fn（`set_reserved_cpu` / `clear_reserved` / `reserved_mask`〔保留核位图读写〕）；合计 289→295，全 safe 非 const。
>
> v1.28.17（2026-12-09，原地追记不升版）：Wave 2CS CP-19 llc_mask——`sched.rs` +1 pub fn（`topo_llc_mask`〔每核同 LLC 域位图读出口——v1 源 = EM 域 `cpu_mask` ∩ 在线掩码，真机 DT/CLIDR 后换真源〕）＋ `runqueue.rs` `Topo` 增两字段（`llc_mask` / `reserved_mask`——字段非 fn 不计）；合计 288→289，全 safe 非 const。
>
> v1.28.16（2026-12-09，原地追记不升版）：Wave 2CP admission band 项——`band.rs` +1 pub fn（`total_util_q12`〔CP-14 M5 补写：全武装带 Σ quota×4096/period 的 Q12 冷配置镜像读出口——deadline admission 头寸显式含 band 预算项〕）；合计 287→288，全 safe 非 const。
>
> v1.28.15（2026-12-09，原地追记不升版）：Wave 2CO PM governor 写面首刀——`dvfs.rs` +1 pub const（`CAP_SRC_PM`〔PM governor 服务终裁与 runtime pressure 内核自适应分席——4→5 来源，聚合面取非零最小值〕）；合计 286→287，全 safe 非 const。
>
> v1.28.14（2026-12-09，原地追记不升版）：Wave 2CL 运行期设备情况 → EAS 放置偏置——`tier.rs` +1 pub fn（`runtime_placement_bias`；热严重 / 熄屏 AOD / 电量储备 → 1〔偏 little〕，nominal / 洪泛 / 内存压力 → 0〔无偏置〕——`eas_place` 在 policy hint 无意见〔0〕时消费，显式 hint 不被覆写）；合计 285→286，全 safe 非 const。
>
> v1.28.12（2026-12-09，原地追记不升版）：Wave 2CJ timer_set 三元组——`sched.rs` +2 pub fn（`set_current_timer_slack` / `clear_current_timer_slack`；`Task.timer_slack_ns` 覆写位，`block_current` 合成读 per-task 帽；0x63 timer_set(deadline, slack, policy) v1 单形 LATE-only——CP-11 最后一项收口）；合计 281→283，全 safe 非 const。
>
> v1.28.11（2026-12-09，原地追记不升版）：Wave 2CI timer slack 网格聚合编排——`tier.rs` +1 pub fn（`timer_coalesce_enabled`；运行期设备情况自适应门：激进深睡 / 热严重 / 熄屏 AOD / 电量储备 / 唤醒洪泛任一命中即开）与 `intent.rs` +1 pub fn（`timer_slack_defer_for_intent_coalesce`；全局帽帽住 IntentProfile 表值 → 网格对齐聚合）；`block_current` 择一消费——门关走旧精确顺延（零漂移）、门开走新聚合（唤醒合并 + 深睡可达）；合计 279→281，全 safe 非 const。
>
> v1.28.10（2026-12-09，原地追记不升版）：Wave 2CH 运行期压力换装——`tier.rs` +4 pub fn（`runtime_pressure` / `set_runtime_pressure` / `runtime_pressure_reset` / `sched_policy_from_caps_and_pressure`；`TypedSpinLock` 保护的 12B 压力快照，整份换装 + 即时重投影；`0x83 policy_bind` 新增 op=8 PRESSURE_COMMIT——**不吃 AI advisor 门**，资格仍由 auth MANAGE 门把守）；合计 275→279，全 safe 非 const。
>
> v1.28.9（2026-12-09，原地追记不升版）：Wave 2CG IntentProfile 表运行时换装——`intent.rs` +3 pub fn（`profile_table_snapshot` / `profile_table_install` / `profile_table_reset`；`TypedSpinLock` 保护的六行整表，缺省逐位等价手表表；`0x83 policy_bind` 新增 op=7 PROFILE_COMMIT——**不吃 AI advisor 门**，资格仍由 auth MANAGE 门把守）；合计 272→275，全 safe 非 const。
>
> v1.28.8（2026-12-09，原地追记不升版）：Wave 2CF EM 默认表全域 32 位——`em_register_qemu_virt()` 的 `cpu_mask` 从 `0xFFFF` 升 `0xFFFF_FFFF`（单域 CPU0-31），`em_is_symmetric_online()` 的在线掩码改 `nr_cpus >= 32 ? 0xFFFF_FFFF : (1 << nr_cpus) - 1`（32 核不再漏 CPU31）；`em_is_symmetric_online` 补入根导出面；合计 271→272，全 safe 非 const。
>
> v1.28.7（2026-12-08，原地追记不升版）：Wave 2CB 激进深睡驻留倍率——`tier.rs` +2 pub fn（`aggressive_deep_idle` / `idle_residency_scale`；`idle_loop` 的 `select_idle_cstate` 输入面消费——C1 穿戴档预测驻留 ×2，更深 C-State 提前回本；`record_idle_wake` 实测回喂不吃倍率）；合计 269→271，全 safe 非 const。
>
> v1.28.6（2026-12-08，原地追记不升版）：Wave 2CA FairBand 后台严格带门——`tier.rs` +1 pub fn（`fair_band_strict_bg`；`sched::init` 消费——C1/C2 移动与穿戴〔+ 热严重/唤醒洪泛/电量储备态〕自动武装 BACKGROUND 带预算，quota/period 走 iprofile 表行，已武装槽不覆写）；合计 268→269，全 safe 非 const。
>
> v1.28.5（2026-12-08，原地追记不升版）：Wave 2BY 众核尾延迟守卫——`tier.rs` +3 pub fn（`prefer_tail_latency_guard` / `idle_lat_constraint_ns_of` / `idle_lat_constraint_ns`；`idle_loop` 的 `select_idle_cstate` 第三参消费——C4 众核帽 C2 150µs）；合计 265→268，全 safe 非 const。
>
> v1.28.4（2026-12-08，原地追记不升版）：Wave 2BX AI advisor 策略门——`tier.rs` +1 pub fn（`ai_advisor_enabled`；`0x83 policy_bind` 写面消费——`C0`/`C1` 及热临界/电量储备态禁写，STATUS 只读不受门）；合计 264→265，全 safe 非 const。
>
> v1.28.3（2026-12-08，原地追记不升版）：Wave 2BV EAS 异构拓扑门——`tier.rs` +1 pub fn（`eas_hetero_enabled`；`place()` 路由面消费，`eas_place`/`eas_pick_place` 决策面不吃——ktest 纯函数面零漂移）；合计 263→264，全 safe 非 const。
>
> v1.28.2（2026-12-08，原地追记不升版）：Wave 2BU `berry-tierface` 调度侧首接——`tier.rs` 新增 4 pub fn（`tier_init` / `sched_policy_from_caps` / `slack_utility_ns` / `slack_background_ns`；`HardwareCaps` re-export），`intent::timer_slack_ns_for_intent` 的 UTILITY/BACKGROUND 两档改读平台分级投影；合计 259→263，全 safe 非 const。
>
> v1.28（2026-12-07）：`stuck` 巡检收拢跨核状态；ktest 改用独立实例，旧的全局复位、状态读取和拨钟出口退役。见 [Wave 2N 决策笔记](../.agents/notes/implemented/2026-12-07-sched-lock-model-wave2n.md)。
>
> 历史版本：v1.27（2026-12-06 升版：遥测环分子先行律——任务↔任务切换计数后于环写，读点先读分母后读环，入档笔记〔遥测环分子先行——任务切换计数后于环写〕——sched.rs +1 pub fn：`note_switch_kt`〔ktest 直调口，unsafe——钉写序〕，141→142；policy.rs 不动 23；合计 256→257；**机提逐文件 142/23/11/7+8/8/5/10/7/4/1/3/19/9〔`grep -oE 'pub (const |unsafe )*(extern "C" )?fn'` 逐文件，合计 257，对拍时点 = 开发线 a167ebb0a 加多核延杀刀加这一刀〕**；unsafe 22→23〔切换发射点的直调口——sched.rs 本文件 unsafe 口 23〕，const 4、extern "C" 5 不动）；v1.26（2026-12-06 升版：多核延杀刀——`process_terminate` / `process_exit` 的群杀加对核环一臂（只标记、归属核在检查点与闲窗消费），入档笔记〔多核延杀——process_terminate 够得着对核环上的线程〕——sched.rs +20 pub fn：观测面五个 `kill_pending_total`/`kill_kicks`/`kill_harvests`/`kill_ckpt_counts`/`kill_tick_at_expiry` 与 ktest、探针口十二个 `kill_stats_reset_kt`/`held_bits_kt`/`steal_transit_empty_kt`/`kill_kick_kt`〔全 safe〕与 `kill_mark_kt`/`kill_take_kt`/`kill_harvest_kt`/`kill_mark_ring_kt`/`rq_link_kt`/`rq_unlink_kt_at`/`steal_transit_set_kt`/`kill_flag_self_kt`〔全 unsafe〕，另加出选资格口 `eligible_kt`〔ktest 口，全 safe——钉带标者不出选〕、让出臂走证 `yield_park_arms`〔观测面，全 safe〕与让出臂收尾口 `yield_park_finalize_kt`〔ktest 口，全 unsafe〕，121→141；policy.rs 不动 23；合计 236→256；**机提逐文件 141/23/11/7+8/8/5/10/7/4/1/3/19/9〔`grep -oE 'pub (const |unsafe )*(extern "C" )?fn'` 逐文件，合计 256，对拍时点 = 开发线 a167ebb0a 加这一刀〕**；unsafe 13→22〔延杀的八个 ktest、探针口与让出臂收尾口——sched.rs 本文件 unsafe 口 22〕，const 4、extern "C" 5 不动）；v1.24（2026-12-05 升版：系统调用结构锁窗出口与退出钩子入口只按锁位清账——两位状态位〔冻结、限流〕不计，入档笔记〔系统调用结构锁窗出口只按锁位清账〕——sched.rs +1 pub fn：`assert_exit_hook_windows_closed_kt`〔ktest 直调口，全 safe〕，120→121；另补登 policy.rs pub fn `unbind_if_gen`〔fe3351c4a ai_probe 刀 2026-12-04 入轨，升版漏迁〕，20→21；合计 232→234；**机提逐文件 121/21/11/7+8/8/5/10/7/4/1/3/19/9〔`grep -oE 'pub (const |unsafe )*(extern "C" )?fn'` 逐文件，合计 234，对拍时点 = 开发线 7e95a056e 加这一刀〕**；unsafe 13、const 4、extern "C" 5 不动）；v1.23（2026-12-04 升版：调度域遗漏审计的调度域小刀四把与回收排水刀并线落地〔wip/sched-omit 的四把小刀四笔 186263ae/ebb67ec/2377e81/ac4e846 与回收排水刀四笔 0ea09db/1283af7/ff9615c/a22627f，2026-12-04 重放在开发线 47f5ed1bc 上——入档笔记〔调度域小刀四把落地〕〔回收排水刀先行形落地〕〕——sched.rs +10 pub fn：四把小刀的 `sleepq_check`/`dl_on_ring_walk_kt`/`current_set_kt` 三个 ktest 直调口与回收排水刀的 `set_reap_pending_hook`/`reapq_len_cpu`/`reapq_len_reaped`/`reapq_len_reaped_cpu`/`reapq_overflow_total`/`reapq_kicks`/`reapq_push_kt` 七个读口与钩子槽，110→120；policy.rs +3：`hazard_set_kt`/`hazard_get_kt`/`active_slot_kt` ktest 直调口，17→20；`promote` 签名改返 `Result<bool, PublishFull>`（三槽满覆盖折 Err 而不再 `expect`——调度审计 S22 止血，计数不动）；`reap_drain`/`reapq_len`/`reapq_pending` 的语义改只看本核槽（REAPQ 每核一份）；合计 219→232；**机提逐文件 120/20/11/7+8/8/5/10/7/4/1/3/19/9〔`grep -oE 'pub (const |unsafe )*(extern "C" )?fn'` 逐文件，合计 232，对拍时点 = 开发线 47f5ed1bc 加这两刀〕**；unsafe 12→13〔`reapq_push_kt`〕，const 4、extern "C" 5 不动）；v1.22（2026-11-30 升版：门控舰队的放置目标——sched.rs 新增 pub fn `set_fleet_cpu(cpu: Option<usize>)`〔门控压测的 master 给自己起的写者钉目标核：`Some(cpu)` = 此后过了 place() 前四条律的任务经 place() 恒落该核，不问 EAS、不看深度失衡判据，`None` = 清除、恢复放置启发式；不可铺核的任务与 `pinned == 0` 的任务不受它影响——它们在 place() 的前几条律里就回家核；目标核越域即 panic〔常开断言〕；调用面 = TLB canary、PP 与 soakload 三个门控 master 和 ktest.rs 的 PTCHURN 臂，生产恒不在席〕与 pub fn `fleet_hits(cpu: usize) -> usize`〔放置目标在各核上的累计采纳数：master 起舰队前后各读一次两个核的计数——对核的差值不小于写者数即目标被读到并采纳，本核的差值为零即目标没写成自己所在核〕，sched.rs 108→110；同版补登 class.rs pub fn `prime_tick_base(now: u64)`〔内核小刀第二批评审清偿 a8236287，2026-11-26 入轨——晚于 v1.21 升版窗 2026-11-24，升版漏迁；手驱样本的 tick 记账基准打底：只写基准、不记账、不碰任务〕，class.rs 18→19；另把 2026-11-24 之后入轨而升版漏迁的 23 条补录入册〔sched.rs 14、stuck.rs 9——stuck.rs 整文件，见文末补录〕；合计 217→219；**机提逐文件 110/17/11/7/8/8/5/10/7/4/1/3/19/9〔`grep -oE 'pub (const |unsafe )*(extern "C" )?fn'` 逐文件，合计 219，对拍时点 = 私密开发线 af1e3174e 加本刀〕**；v1.21（2026-11-24 升版：TLS 寄存器协议刀签名扩参随迁〔ca8e1a1b8，2026-11-22 17:42 落库经 #728 2026-11-23 入轨——早于 v1.20 升版窗 2026-11-23，v1.20 只迁 sq_is_held 计数面而漏迁本笔签名面〕——sched.rs `try_prepare_user`/`try_spawn_user` + task.rs `Task::new_user_with_as`/`Task::try_new_user_with_as` 四 pub fn 签名各扩 `tls: [usize; 4]` 第四参〔位置在 `arg1` 与 `sp0_va` 之间；X-4e 根治：process_start(0x32) add-only 第 6 参 x6 = TLS 四元组描述符 vaddr/filesz/memsz/align，null = 缺席哨兵；装载侧单源 berry-loader elf_head 首 PT_TLS 提取（ElfHead.tls + BadSegment 几何门），经 `Task::try_new_user_with_as` → `TaskContext::new_user` 任务上下文 r[4..7]（x23..x26）→ user_entry_trampoline 落子入口 x2..x5，crt0 _start 四参直传 berry_tls_setup〕；**计数 193 不动**〔纯扩参零增删——机提逐文件 94/17/11/7/8/8/5/10/7/4/1/3/18 恒等，sched.rs 94 + task.rs 5 两文件均不动，对拍时点 HEAD abe5e83a9〕；v1.20（2026-11-23 升版：w38 F1 保命批 sq_is_held 随迁〔01a194159，2026-11-22 17:05 落库经 b977264d8 17:32 入轨——晚于 v1.19 升版窗 04:42 同日，影抄零随迁〕——sched.rs 新增 pub fn `sq_is_held() -> bool`〔查询当前任务/执行流是否已持有 SLEEPQ 锁：只读 held_locks 位 HELD_SQ，CURRENT 空窗恒 false——kernel 侧跨层析构路径锁序判别面，channel.rs:196 与 process.rs:390 两消费点 `!kl_held() || sq_is_held()` 形；`sq_lock` 的姊妹查询形——取锁/放锁/查询三面族齐〕，sched.rs 93→94、合计 192→193，全 safe 非 const）；v1.19（2026-11-22 升版：遥测进程账读口 op=4 刀随迁〔2310da74c，2026-11-19 经 dd5660dbf 合并窗入 base〕——sched.rs 新增 pub fn `for_each_inflight_task(mut f: impl FnMut(&Task))`〔遍历全体在役任务：SLEEPQ 头→尾 ＋ 双 RQ 环走查三并集，0x84 op=4 三并集任务快照的遍历基座；`for_each_runnable` 的姊妹形——本核环 → 全体在役面〕，sched.rs 92→93、合计 191→192）；v1.18（2026-11-20 勘正：正文 `pick_next_preempt` 条目与 `pick_inner` 引用系合并前幻影——末笔合并 1e7872196 形胜替换我方 pick_next_preempt 形（语义等价：解冻→扫描→带门→出选，DL-B4 钉板），条目行/`pick_next_filtered` 行/class.rs 计数行已改登 W3-Q93 `Fair::pick_next_if_above` 实形〔五参；v1.13 版史叙述保留原名〕；2026-11-19 升版：机会五③密度账本化〔e547df7da，04 号审计收官件——04 号全部行动项+五件挂账债清偿〕——sched.rs +2 pub fn〔`density_reclass_kt`/`dens_on_ring_walk_kt`，ktest 跨 crate 出口对〕+ runqueue.rs +3 pub fn〔`Runqueue::int_count`/`util_count` 密度账本读对 + `resync_density` 洗账面〕，186→191）；v1.17（2026-11-19 升版：预算授片分派刀——TaskClass 新 pub `grant_cycles_of(&self, t)` per-task 面〔+1，186；dl_grant 前置 deadline×budget>0 双门命中返 budget、回落 class 面——八授片点+idle 统一换臂单习语〕；sliceface 新律 dl_grant 系 balface 域外不计）；v1.16（2026-11-19 升版：探针族退役刀——spin.rs `set_spin_bark` 退役〔186→185，spin_bark 族随 hb/STUCK/PULL_CNT/EAS 日志/sS2b 打印探针族退役〕；balface `canary_due`/`CANARY_PERIOD` 为 bal 模块面〔计数归 balface 域不在本口径〕）；v1.15（2026-11-18 升版：深 park 醒源刀——sched.rs `nearest_dl_throttle_wake` + `nearest_deadline_park` 两 pub fn〔风暴修两形分离：park 三源形/park 武装点专用，忙核 nearest_deadline 刻意不含第三源〕；**计数机提正身 186**〔v1.14 的 183 与 v1.14a 补登的 184 均系低估，逐文件重数勘误——sched.rs 88→90〕）；v1.14（2026-11-17 升版：04 号审计机会四①②——band.rs 新增 pub `quota_cycles_of`〔+1，182→183；武装槽 quota 镜像读——band_on 同款读法，grant/rearm 三消费点经 class.rs 私有 quantum_cached 免每授片 cntfrq MRS+u128 软除法〕+ `FairBand::consume` 签名扩 now 参〔now 线程化——tick 入口单读传三消费点，四读归二；语义差=单边保守微差文档化〕；arm 保持现算=数据流「现算→configure→槽镜像」单向）；v1.13（2026-11-17 升版：04 号审计机会一②双圈合一——sched/src pub fn 面一动一退役：class.rs `Fair::pick_next_preempt` 新增〔16→17——抢占单圈门控形出选：scan_filtered 出选 + 扫尾门控行读胜者 pre-apply eff，miss 零副作用；try_preempt 双圈（探峰+出选）合一的消费面，`has_eff_above_filtered` 唯一消费者迁移〕+ runqueue.rs `has_eff_above_filtered` 退役〔`pub(crate)` 不在机提口径、计数不动——PickFilter 退役改形先例；影抄本就无行（历史缺登），退役后行集对齐〕，合计 181→182（+1 pub fn——退役项 `has_eff_above_filtered` 系 `pub(crate)` 从不在机提口径，runqueue.rs 计数不变仍 7；新 fn safe 非 const）；连带滚新：preempt_checkpoint 行补 0ea3d11ad len<=1 门+count==0 双门陈账〔机会一①/③——③计数移窗已随该刀落地〕）；v1.12（2026-11-17 升版：SMP-01 F3/F4 + CP-09 EAS M2 随迁——v1.11 对拍时点 b046aeb2 后三笔改 sched/src pub fn 面：0d02a3db〔F3 锁面收口〕spin.rs `try_acquire`〔4→5〕+ sched.rs `try_rq_lock`/`try_rq_unlock`〔84→86——band tick 环扫撕裂窗非阻塞 RQ 锁，可用→扫/不可用→跳过永不 wedge〕、c1f695be〔F4 wake 重放+band 偷取〕sched.rs `steal_band_rank`〔86→87——F4 band 感知偷取排序，STEAL_RANK_COMPAT/DEPRIOR/PROTECT 三常量锚〕+ policy.rs `placement_hint_ungated`〔16→17——F4 ungated 直读出口，消费面接线在途〕、dcf359c5〔CP-09 EAS M2+四带全开〕em.rs `em_max_capacity_of_cpu`〔6→7——overutil 域修：本核相对本域容量，修域 0 硬编码〕，合计 175→181（六 fn 全 safe 非 const，const 4/unsafe 8/extern "C" 4 不变）；2026-11-17 系统审计 S2 补录五条〔steal_band_rank/try_rq_lock/try_rq_unlock/placement_hint_ungated/SpinLock::try_acquire——34cbd255b 后漏同步〕已并入本版口径，其头注滚新 180 系漏计 CP-09 `em_max_capacity_of_cpu` 同窗竞速，本版勘正 181；v1.11：2026-11-16 升版：跨根收口随迁〔c3717d95c——origin/main 显示线并回 wip/sched-1.1，2026-11-16〕——v1.10 对拍时点 85434cb6d 后四笔改 sched/src pub fn 面：e648147a〔第五轮终验 FairBand 四 API 行为差异化〕class.rs +8 fn〔8→16——`FairBand::quantum_cycles`/`period_cycles`/`arm`/`consume`/`period_check`/`throttle_all`/`unthrottle_all` + `TaskClass::grant_cycles`〕、5131ebcd〔SMP 全路径+可观测性〕band.rs +3 fn〔7→10——`any_armed`/`nearest_throttle_wake` 于 02634905 补、`lazy_enforce`〕+ stats.rs 新档 3 fn〔OBS-01 观测面，第 14 文件〕+ util.rs +1 fn〔7→8——`util_idle_fold`〕+ sched.rs +1 fn〔`current_task_name`，cbox 读面 037ea2e1〕、02634905〔F5+F6〕sched.rs +1 fn〔82→84——`throttle_yield_due`〕，合计 158→175（十七 fn 全 safe 非 const，const 4/unsafe 8/extern "C" 4 不变；对象口径 13→14 文件）；v1.10：水通管道随迁〔10297ac22，63fbca1c9 合流入 base〕——06 号 §5「水通管道」双管道首接：class.rs 新增 `class_of_task`〔class 赋值面单源——`intent_effective` 经 `class_fair_intent` 工厂查表动态派生 `TaskClass`，零缓存〕+ `FairBand::yield_slice_return`/`TaskClass::yield_slice_return`/`TaskClass::band` 三 fn〔4→8〕；sched.rs 新增 `eas_pick_place`〔纯决策面，ktest 钉板对象〕/`eas_place`〔现役面收集+决策——place() 的 SMP 消费面〕双 fn〔80→82〕，合计 152→158（六 fn 全 safe 非 const，const 4/unsafe 8/extern "C" 4 不变）；连带收口 `class_fair_intent` 条目——集成面已接（水通管道任务①），现役集口径改首批 0x02/0x03）；v1.9：2026-11-16 升版：调度深水区收官 timer slack 随迁〔988944e09〕——`intent.rs` 新增 `set_timer_slack_ns`/`timer_slack_ns`/`timer_slack_defer` 三 fn〔CP-11 §3.8 系统缺省 timer slack：boot-params 第三键存取双 fn + LATE-only 顺延判定律消费面，4→7〕，合计 149→152（三 fn 全 safe 非 const，const 4/unsafe 8/extern "C" 4 不变）；v1.8：2026-11-15 升版：A 线审计 §4 漏登收口——补登 `sched/src/oneshot.rs`（第 13 文件，`tighten_deadline` 1 fn〔c3022903b 忙核 arm-to-nearest-deadline 收紧律，lib.rs:53 已 `pub use`；v1.7 升版时该件在途未并故缺席〕），对象口径 12→13 文件、合计 148→149（sched.rs 80 逐文件口径不变——「12 文件 148」系 oneshot 缺席非虚计，非逐文件重算差）；v1.7：2026-11-15 升版：调度终窗 idle 闭合+M4 骨架〔01cd881b〕——`spawn_user_env` 新 fn〔sched.rs 79→80，boot env 旗标面 x1 递 EL0 服务〕+ `try_prepare_user`/`try_spawn_user` 签名扩 `arg1` 参 + `band_of`〔policy.rs 15→16，band 选择位读出口——v1 恒 `BAND_SEL_NONE` 纯预留〕+ `FairBand::new`/`class_fair_intent`〔class.rs 2→4，Intent M4 带实例工厂〕，合计 144→148、const 3→4；v1.6：P2-2 退出异步化〔9791a99〕新增 `set_reap_post_hook` 单 fn（sched.rs 78→79）——`reap_drain` 尾钩子槽，kernel 侧 pending ht-drain 队列的异步排水入口，合计 143→144；v1.5：PI 形 B 修复〔42a794e0〕新增 `pi_rq_lock`/`pi_rq_unlock`/`for_each_runnable`/`rq_insert_kt`/`rq_unlink_kt` 五 fn（sched.rs 73→78）+ G5 bootparams〔345739e1〕新增 `set_intent_default`/`intent_default` 双 fn（intent.rs 2→4），合计 136→143；v1.4：daa5ef7e perf(pi) 全图重推门控新增 `pi_recompute_needed`/`pi_boost_recount` 双计数闸门 fn，sched.rs 71→73、合计 134→136；v1.3：W3-Q16 HDR 形状与分位数学外迁随迁——`bucket_of`/`bucket_upper`/`Hdr`/`CpuHdr` 等 12 项转 re-export 单源 `berry_hdrface`，hdr.rs 20→8 机械壳，计数 146→134；v1.2：W3-Q13 `intent_valid` 外迁随迁 147→146）｜ 对象：`sched/` crate（`berry-sched`，15 文件）｜ 审计口径：**219 个 `pub fn`**（v1.22：门控舰队的放置目标 sched.rs +2 `set_fleet_cpu`/`fleet_hits`〔全 safe 非 const——门控压测的放置目标与采纳数，调用面 = TLB canary、PP 与 soakload 三个 master 和 ktest.rs 的 PTCHURN 臂〕+ 内核小刀第二批评审清偿 a8236287 class.rs +1 `prime_tick_base`〔补登〕+ 2026-11-24 之后入轨而升版漏迁的 23 条〔sched.rs 14、stuck.rs 9，见文末补录〕，193→219；v1.21：TLS 寄存器协议刀 ca8e1a1b8 四 fn 签名扩 `tls` 参——sched.rs `try_prepare_user`/`try_spawn_user` + task.rs `Task::new_user_with_as`/`Task::try_new_user_with_as`〔纯扩参计数不动〕；v1.20：w38 F1 保命批 01a194159 sched.rs +1 `sq_is_held`〔全 safe 非 const——SLEEPQ 持有查询面，kernel channel/process 两消费点〕；v1.19：遥测 op=4 刀 2310da74c sched.rs +1〔`for_each_inflight_task`——SLEEPQ＋双 RQ 三并集遍历，0x84 op=4 快照基座〕；v1.18：机会五③密度账本化 e547df7da runqueue +3〔int_count/util_count/resync_density〕+ sched +2〔density_reclass_kt/dens_on_ring_walk_kt〕；v1.17：预算授片 class.rs +1 grant_cycles_of；v1.16：探针族退役 spin.rs −1〔set_spin_bark〕；v1.15 机提正身：醒源刀 sched.rs +2〔nearest_dl_throttle_wake/nearest_deadline_park〕且逐文件重数勘误——v1.14/v1.14a 期 183/184 均低估 1-2；v1.14：机会四 band.rs `quota_cycles_of` +1〔182→183〕；v1.13 复算勘正〔181→182 正身随本版一并落〕：机会一② class.rs +1〔`pick_next_preempt`〕→ 182——退役项 `has_eff_above_filtered` 系 `pub(crate)` 不在本口径、runqueue 7 不动〔初版「181 不变」为误〕；v1.12 勘正：2026-11-17 系统审计 S2 滚新 180 漏计 CP-09 `em_max_capacity_of_cpu`〔dcf359c5 同窗竞速〕，本版机提复算 181；含 `pub const fn` / `pub unsafe fn` / `pub unsafe extern "C" fn`，逐文件机提 + 人工核对 + sched/ 14 文件全量复核〔v1.12 重数：`grep -oE 'pub (const |unsafe )*(extern "C" )?fn'` 逐文件=10/16/7/8/7/0/1/17/7/87/5/3/5/8 合计 181；初估 132 为低估）；v1.25（2026-12-06 升版：开机演示绑表前留底、解表时还原——berry-power 的策略表不再被演示清掉，入档笔记〔开机演示绑表前留底解表时还原〕——policy.rs +2 pub fn：`bind_stashed`〔留底在位的表并绑新表，同一把写者锁窗〕、`restore_stash_if_gen`〔按世代还原留底〕，全 safe，21→23；合计 234→236；**机提逐文件 121/23/11/7+8/8/5/10/7/4/1/3/19/9〔`grep -oE 'pub (const |unsafe )*(extern "C" )?fn'` 逐文件，合计 236，对拍时点 = 开发线 7e95a056e 加这一刀〕**；unsafe 13、const 4、extern "C" 5 不动）；v1.23（2026-12-04 升版：调度域遗漏审计的调度域小刀四把与回收排水刀并线落地〔wip/sched-omit 的四把小刀四笔 186263ae/ebb67ec/2377e81/ac4e846 与回收排水刀四笔 0ea09db/1283af7/ff9615c/a22627f，2026-12-04 重放在开发线 47f5ed1bc 上——入档笔记〔调度域小刀四把落地〕〔回收排水刀先行形落地〕〕——sched.rs +10 pub fn：四把小刀的 `sleepq_check`/`dl_on_ring_walk_kt`/`current_set_kt` 三个 ktest 直调口与回收排水刀的 `set_reap_pending_hook`/`reapq_len_cpu`/`reapq_len_reaped`/`reapq_len_reaped_cpu`/`reapq_overflow_total`/`reapq_kicks`/`reapq_push_kt` 七个读口与钩子槽，110→120；policy.rs +3：`hazard_set_kt`/`hazard_get_kt`/`active_slot_kt` ktest 直调口，17→20；`promote` 签名改返 `Result<bool, PublishFull>`（三槽满覆盖折 Err 而不再 `expect`——调度审计 S22 止血，计数不动）；`reap_drain`/`reapq_len`/`reapq_pending` 的语义改只看本核槽（REAPQ 每核一份）；合计 219→232；**机提逐文件 120/20/11/7+8/8/5/10/7/4/1/3/19/9〔`grep -oE 'pub (const |unsafe )*(extern "C" )?fn'` 逐文件，合计 232，对拍时点 = 开发线 47f5ed1bc 加这两刀〕**；unsafe 12→13〔`reapq_push_kt`〕，const 4、extern "C" 5 不动）；v1.22（2026-11-30 升版：门控舰队的放置目标——sched.rs 新增 pub fn `set_fleet_cpu(cpu: Option<usize>)`〔门控压测的 master 给自己起的写者钉目标核：`Some(cpu)` = 此后过了 place() 前四条律的任务经 place() 恒落该核，不问 EAS、不看深度失衡判据，`None` = 清除、恢复放置启发式；不可铺核的任务与 `pinned == 0` 的任务不受它影响——它们在 place() 的前几条律里就回家核；目标核越域即 panic〔常开断言〕；调用面 = TLB canary、PP 与 soakload 三个门控 master 和 ktest.rs 的 PTCHURN 臂，生产恒不在席〕与 pub fn `fleet_hits(cpu: usize) -> usize`〔放置目标在各核上的累计采纳数：master 起舰队前后各读一次两个核的计数——对核的差值不小于写者数即目标被读到并采纳，本核的差值为零即目标没写成自己所在核〕，sched.rs 108→110；同版补登 class.rs pub fn `prime_tick_base(now: u64)`〔内核小刀第二批评审清偿 a8236287，2026-11-26 入轨——晚于 v1.21 升版窗 2026-11-24，升版漏迁；手驱样本的 tick 记账基准打底：只写基准、不记账、不碰任务〕，class.rs 18→19；另把 2026-11-24 之后入轨而升版漏迁的 23 条补录入册〔sched.rs 14、stuck.rs 9——stuck.rs 整文件，见文末补录〕；合计 217→219；**机提逐文件 110/17/11/7/8/8/5/10/7/4/1/3/19/9〔`grep -oE 'pub (const |unsafe )*(extern "C" )?fn'` 逐文件，合计 219，对拍时点 = 私密开发线 af1e3174e 加本刀〕**；v1.21（2026-11-24 升版：TLS 寄存器协议刀签名扩参随迁〔ca8e1a1b8，2026-11-22 17:42 落库经 #728 2026-11-23 入轨——早于 v1.20 升版窗 2026-11-23，v1.20 只迁 sq_is_held 计数面而漏迁本笔签名面〕——sched.rs `try_prepare_user`/`try_spawn_user` + task.rs `Task::new_user_with_as`/`Task::try_new_user_with_as` 四 pub fn 签名各扩 `tls: [usize; 4]` 第四参〔位置在 `arg1` 与 `sp0_va` 之间；X-4e 根治：process_start(0x32) add-only 第 6 参 x6 = TLS 四元组描述符 vaddr/filesz/memsz/align，null = 缺席哨兵；装载侧单源 berry-loader elf_head 首 PT_TLS 提取（ElfHead.tls + BadSegment 几何门），经 `Task::try_new_user_with_as` → `TaskContext::new_user` 任务上下文 r[4..7]（x23..x26）→ user_entry_trampoline 落子入口 x2..x5，crt0 _start 四参直传 berry_tls_setup〕；**计数 193 不动**〔纯扩参零增删——机提逐文件 94/17/11/7/8/8/5/10/7/4/1/3/18 恒等，sched.rs 94 + task.rs 5 两文件均不动，对拍时点 HEAD abe5e83a9〕；v1.20（2026-11-23 升版：w38 F1 保命批 sq_is_held 随迁〔01a194159，2026-11-22 17:05 落库经 b977264d8 17:32 入轨——晚于 v1.19 升版窗 04:42 同日，影抄零随迁〕——sched.rs 新增 pub fn `sq_is_held() -> bool`〔查询当前任务/执行流是否已持有 SLEEPQ 锁：只读 held_locks 位 HELD_SQ，CURRENT 空窗恒 false——kernel 侧跨层析构路径锁序判别面，channel.rs:196 与 process.rs:390 两消费点 `!kl_held() || sq_is_held()` 形；`sq_lock` 的姊妹查询形——取锁/放锁/查询三面族齐〕，sched.rs 93→94、合计 192→193，全 safe 非 const）；v1.19（2026-11-22 升版：遥测进程账读口 op=4 刀随迁〔2310da74c，2026-11-19 经 dd5660dbf 合并窗入 base〕——sched.rs 新增 pub fn `for_each_inflight_task(mut f: impl FnMut(&Task))`〔遍历全体在役任务：SLEEPQ 头→尾 ＋ 双 RQ 环走查三并集，0x84 op=4 三并集任务快照的遍历基座；`for_each_runnable` 的姊妹形——本核环 → 全体在役面〕，sched.rs 92→93、合计 191→192）；v1.18（2026-11-20 勘正：正文 `pick_next_preempt` 条目与 `pick_inner` 引用系合并前幻影——末笔合并 1e7872196 形胜替换我方 pick_next_preempt 形（语义等价：解冻→扫描→带门→出选，DL-B4 钉板），条目行/`pick_next_filtered` 行/class.rs 计数行已改登 W3-Q93 `Fair::pick_next_if_above` 实形〔五参；v1.13 版史叙述保留原名〕；2026-11-19 升版：机会五③密度账本化〔e547df7da，04 号审计收官件——04 号全部行动项+五件挂账债清偿〕——sched.rs +2 pub fn〔`density_reclass_kt`/`dens_on_ring_walk_kt`，ktest 跨 crate 出口对〕+ runqueue.rs +3 pub fn〔`Runqueue::int_count`/`util_count` 密度账本读对 + `resync_density` 洗账面〕，186→191）；v1.17（2026-11-19 升版：预算授片分派刀——TaskClass 新 pub `grant_cycles_of(&self, t)` per-task 面〔+1，186；dl_grant 前置 deadline×budget>0 双门命中返 budget、回落 class 面——八授片点+idle 统一换臂单习语〕；sliceface 新律 dl_grant 系 balface 域外不计）；v1.16（2026-11-19 升版：探针族退役刀——spin.rs `set_spin_bark` 退役〔186→185，spin_bark 族随 hb/STUCK/PULL_CNT/EAS 日志/sS2b 打印探针族退役〕；balface `canary_due`/`CANARY_PERIOD` 为 bal 模块面〔计数归 balface 域不在本口径〕）；v1.15（2026-11-18 升版：深 park 醒源刀——sched.rs `nearest_dl_throttle_wake` + `nearest_deadline_park` 两 pub fn〔风暴修两形分离：park 三源形/park 武装点专用，忙核 nearest_deadline 刻意不含第三源〕；**计数机提正身 186**〔v1.14 的 183 与 v1.14a 补登的 184 均系低估，逐文件重数勘误——sched.rs 88→90〕）；v1.14（2026-11-17 升版：04 号审计机会四①②——band.rs 新增 pub `quota_cycles_of`〔+1，182→183；武装槽 quota 镜像读——band_on 同款读法，grant/rearm 三消费点经 class.rs 私有 quantum_cached 免每授片 cntfrq MRS+u128 软除法〕+ `FairBand::consume` 签名扩 now 参〔now 线程化——tick 入口单读传三消费点，四读归二；语义差=单边保守微差文档化〕；arm 保持现算=数据流「现算→configure→槽镜像」单向）；v1.13（2026-11-17 升版：04 号审计机会一②双圈合一——sched/src pub fn 面一动一退役：class.rs `Fair::pick_next_preempt` 新增〔16→17——抢占单圈门控形出选：scan_filtered 出选 + 扫尾门控行读胜者 pre-apply eff，miss 零副作用；try_preempt 双圈（探峰+出选）合一的消费面，`has_eff_above_filtered` 唯一消费者迁移〕+ runqueue.rs `has_eff_above_filtered` 退役〔`pub(crate)` 不在机提口径、计数不动——PickFilter 退役改形先例；影抄本就无行（历史缺登），退役后行集对齐〕，合计 181→182（+1 pub fn——退役项 `has_eff_above_filtered` 系 `pub(crate)` 从不在机提口径，runqueue.rs 计数不变仍 7；新 fn safe 非 const）；连带滚新：preempt_checkpoint 行补 0ea3d11ad len<=1 门+count==0 双门陈账〔机会一①/③——③计数移窗已随该刀落地〕）；v1.12（2026-11-17 升版：SMP-01 F3/F4 + CP-09 EAS M2 随迁——v1.11 对拍时点 b046aeb2 后三笔改 sched/src pub fn 面：0d02a3db〔F3 锁面收口〕spin.rs `try_acquire`〔4→5〕+ sched.rs `try_rq_lock`/`try_rq_unlock`〔84→86——band tick 环扫撕裂窗非阻塞 RQ 锁，可用→扫/不可用→跳过永不 wedge〕、c1f695be〔F4 wake 重放+band 偷取〕sched.rs `steal_band_rank`〔86→87——F4 band 感知偷取排序，STEAL_RANK_COMPAT/DEPRIOR/PROTECT 三常量锚〕+ policy.rs `placement_hint_ungated`〔16→17——F4 ungated 直读出口，消费面接线在途〕、dcf359c5〔CP-09 EAS M2+四带全开〕em.rs `em_max_capacity_of_cpu`〔6→7——overutil 域修：本核相对本域容量，修域 0 硬编码〕，合计 175→181（六 fn 全 safe 非 const，const 4/unsafe 8/extern "C" 4 不变）；2026-11-17 系统审计 S2 补录五条〔steal_band_rank/try_rq_lock/try_rq_unlock/placement_hint_ungated/SpinLock::try_acquire——34cbd255b 后漏同步〕已并入本版口径，其头注滚新 180 系漏计 CP-09 `em_max_capacity_of_cpu` 同窗竞速，本版勘正 181；v1.11：2026-11-16 升版：跨根收口随迁〔c3717d95c——origin/main 显示线并回 wip/sched-1.1，2026-11-16〕——v1.10 对拍时点 85434cb6d 后四笔改 sched/src pub fn 面：e648147a〔第五轮终验 FairBand 四 API 行为差异化〕class.rs +8 fn〔8→16——`FairBand::quantum_cycles`/`period_cycles`/`arm`/`consume`/`period_check`/`throttle_all`/`unthrottle_all` + `TaskClass::grant_cycles`〕、5131ebcd〔SMP 全路径+可观测性〕band.rs +3 fn〔7→10——`any_armed`/`nearest_throttle_wake` 于 02634905 补、`lazy_enforce`〕+ stats.rs 新档 3 fn〔OBS-01 观测面，第 14 文件〕+ util.rs +1 fn〔7→8——`util_idle_fold`〕+ sched.rs +1 fn〔`current_task_name`，cbox 读面 037ea2e1〕、02634905〔F5+F6〕sched.rs +1 fn〔82→84——`throttle_yield_due`〕，合计 158→175（十七 fn 全 safe 非 const，const 4/unsafe 8/extern "C" 4 不变；对象口径 13→14 文件）；v1.10：水通管道随迁〔10297ac22，63fbca1c9 合流入 base〕——06 号 §5「水通管道」双管道首接：class.rs 新增 `class_of_task`〔class 赋值面单源——`intent_effective` 经 `class_fair_intent` 工厂查表动态派生 `TaskClass`，零缓存〕+ `FairBand::yield_slice_return`/`TaskClass::yield_slice_return`/`TaskClass::band` 三 fn〔4→8〕；sched.rs 新增 `eas_pick_place`〔纯决策面，ktest 钉板对象〕/`eas_place`〔现役面收集+决策——place() 的 SMP 消费面〕双 fn〔80→82〕，合计 152→158（六 fn 全 safe 非 const，const 4/unsafe 8/extern "C" 4 不变）；连带收口 `class_fair_intent` 条目——集成面已接（水通管道任务①），现役集口径改首批 0x02/0x03）；v1.9：2026-11-16 升版：调度深水区收官 timer slack 随迁〔988944e09〕——`intent.rs` 新增 `set_timer_slack_ns`/`timer_slack_ns`/`timer_slack_defer` 三 fn〔CP-11 §3.8 系统缺省 timer slack：boot-params 第三键存取双 fn + LATE-only 顺延判定律消费面，4→7〕，合计 149→152（三 fn 全 safe 非 const，const 4/unsafe 8/extern "C" 4 不变）；v1.8：2026-11-15 升版：A 线审计 §4 漏登收口——补登 `sched/src/oneshot.rs`（第 13 文件，`tighten_deadline` 1 fn〔c3022903b 忙核 arm-to-nearest-deadline 收紧律，lib.rs:53 已 `pub use`；v1.7 升版时该件在途未并故缺席〕），对象口径 12→13 文件、合计 148→149（sched.rs 80 逐文件口径不变——「12 文件 148」系 oneshot 缺席非虚计，非逐文件重算差）；v1.7：2026-11-15 升版：调度终窗 idle 闭合+M4 骨架〔01cd881b〕——`spawn_user_env` 新 fn〔sched.rs 79→80，boot env 旗标面 x1 递 EL0 服务〕+ `try_prepare_user`/`try_spawn_user` 签名扩 `arg1` 参 + `band_of`〔policy.rs 15→16，band 选择位读出口——v1 恒 `BAND_SEL_NONE` 纯预留〕+ `FairBand::new`/`class_fair_intent`〔class.rs 2→4，Intent M4 带实例工厂〕，合计 144→148、const 3→4；v1.6：P2-2 退出异步化〔9791a99〕新增 `set_reap_post_hook` 单 fn（sched.rs 78→79）——`reap_drain` 尾钩子槽，kernel 侧 pending ht-drain 队列的异步排水入口，合计 143→144；v1.5：PI 形 B 修复〔42a794e0〕新增 `pi_rq_lock`/`pi_rq_unlock`/`for_each_runnable`/`rq_insert_kt`/`rq_unlink_kt` 五 fn（sched.rs 73→78）+ G5 bootparams〔345739e1〕新增 `set_intent_default`/`intent_default` 双 fn（intent.rs 2→4），合计 136→143；v1.4：daa5ef7e perf(pi) 全图重推门控新增 `pi_recompute_needed`/`pi_boost_recount` 双计数闸门 fn，sched.rs 71→73、合计 134→136；v1.3：W3-Q16 HDR 形状与分位数学外迁随迁——`bucket_of`/`bucket_upper`/`Hdr`/`CpuHdr` 等 12 项转 re-export 单源 `berry_hdrface`，hdr.rs 20→8 机械壳，计数 146→134；v1.2：W3-Q13 `intent_valid` 外迁随迁 147→146）｜ 对象：`sched/` crate（`berry-sched`，15 文件）｜ 审计口径：**219 个 `pub fn`**（v1.22：门控舰队的放置目标 sched.rs +2 `set_fleet_cpu`/`fleet_hits`〔全 safe 非 const——门控压测的放置目标与采纳数，调用面 = TLB canary、PP 与 soakload 三个 master 和 ktest.rs 的 PTCHURN 臂〕+ 内核小刀第二批评审清偿 a8236287 class.rs +1 `prime_tick_base`〔补登〕+ 2026-11-24 之后入轨而升版漏迁的 23 条〔sched.rs 14、stuck.rs 9，见文末补录〕，193→219；v1.21：TLS 寄存器协议刀 ca8e1a1b8 四 fn 签名扩 `tls` 参——sched.rs `try_prepare_user`/`try_spawn_user` + task.rs `Task::new_user_with_as`/`Task::try_new_user_with_as`〔纯扩参计数不动〕；v1.20：w38 F1 保命批 01a194159 sched.rs +1 `sq_is_held`〔全 safe 非 const——SLEEPQ 持有查询面，kernel channel/process 两消费点〕；v1.19：遥测 op=4 刀 2310da74c sched.rs +1〔`for_each_inflight_task`——SLEEPQ＋双 RQ 三并集遍历，0x84 op=4 快照基座〕；v1.18：机会五③密度账本化 e547df7da runqueue +3〔int_count/util_count/resync_density〕+ sched +2〔density_reclass_kt/dens_on_ring_walk_kt〕；v1.17：预算授片 class.rs +1 grant_cycles_of；v1.16：探针族退役 spin.rs −1〔set_spin_bark〕；v1.15 机提正身：醒源刀 sched.rs +2〔nearest_dl_throttle_wake/nearest_deadline_park〕且逐文件重数勘误——v1.14/v1.14a 期 183/184 均低估 1-2；v1.14：机会四 band.rs `quota_cycles_of` +1〔182→183〕；v1.13 复算勘正〔181→182 正身随本版一并落〕：机会一② class.rs +1〔`pick_next_preempt`〕→ 182——退役项 `has_eff_above_filtered` 系 `pub(crate)` 不在本口径、runqueue 7 不动〔初版「181 不变」为误〕；v1.12 勘正：2026-11-17 系统审计 S2 滚新 180 漏计 CP-09 `em_max_capacity_of_cpu`〔dcf359c5 同窗竞速〕，本版机提复算 181；含 `pub const fn` / `pub unsafe fn` / `pub unsafe extern "C" fn`，逐文件机提 + 人工核对 + sched/ 14 文件全量复核〔v1.12 重数：`grep -oE 'pub (const |unsafe )*(extern "C" )?fn'` 逐文件=10/16/7/8/7/0/1/17/7/87/5/3/5/8 合计 181；初估 132 为低估）
> 事实源 = 源码 doc 注释首行（提取时点 2026-11-08，2026-11-11 增量对拍至 daa5ef7e，2026-11-13 增量对拍至 f44c2ba8/HEAD，2026-11-15 增量对拍至 01cd881b/HEAD，2026-11-15 v1.8 补登对拍至 4f673f206/HEAD——oneshot.rs 全量复核，2026-11-16 v1.9 增量对拍至 988944e09/HEAD——intent.rs timer slack 三 fn 全量复核，2026-11-16 v1.10 增量对拍至 85434cb6d/HEAD——水通管道六 fn + class_fair_intent 集成面收口全量复核，2026-11-16 v1.11 增量对拍至 HEAD〔b046aeb2 基线〕——跨根收口四笔〔e648147a/5131ebcd/02634905/037ea2e1〕十七 fn 全量复核，2026-11-17 v1.14 增量对拍至 HEAD〔630597a72 基线〕——机会四①②一动一扩参全量复核（计数 183），2026-11-17 v1.13 增量对拍至 HEAD〔095d41d13 基线〕——机会一②一动一退役全量复核（计数勘正 182），2026-11-17 v1.12 增量对拍至 HEAD〔a11977b8 基线〕——F3/F4/CP-09 三笔六 fn 全量复核，**补录块四签名凭空拼形 2026-11-17 车队窗遗漏审查〔wf_c99667d9-89a〕捕获按源回改**——详见补录节勘正注；2026-11-19 v1.18 增量对拍至 HEAD〔5b0aeffa1 基线〕——机会五③密度账本化〔e547df7da〕五 fn 全量复核（计数 191），base 前进窗 W2 代偿随迁；2026-11-22 v1.19 增量对拍至 HEAD〔2e6274d279 基线〕——遥测 op=4 刀〔2310da74c〕一 fn 全量复核（计数 192），W2 影抄随迁，2026-11-23 v1.20 增量对拍至 HEAD〔b977264d8 后谱系——01a194159 w38 F1 保命批〕——sq_is_held 一 fn 全量复核（计数 193），W2 影抄随迁，2026-11-30 v1.22 增量对拍至私密开发线 af1e3174e 加本刀〔门控舰队的放置目标 + 内核小刀第二批 a8236287 补登 + 2026-11-24 之后入轨而漏迁的 23 条补录〕——`set_fleet_cpu`/`fleet_hits`/`prime_tick_base` 三 fn 与补录 23 fn 全量复核（机提计数 219））；本文是影抄不是立法——签名冲突时以 `sched/src/` 为准并回改本文。

## 使用方法

- **查 API**：按下方十个模块分组浏览（附：自旋锁不计）；每条目格式为签名 + `> 模块 | 一句话描述`（描述提自该函数 doc 注释首行，`[`链接`]` 已清洗）。
- **调用路径**：所有条目均可经 crate 根 `berry_sched::` 直达（`sched/src/lib.rs` 的 `pub use` 扁平再导出）；未导出者（如 `Runqueue::link_back`）标注 `pub(crate)`。
- **unsafe 条目**：签名标 `unsafe` 者携带 Safety 契约（IRQ 上下文/锁窗/C-ABI 槽），调用前读源码对应 `# Safety` 节。
- **trait 面**：`SchedClass` 的 `enqueue`/`dequeue`/`pick_next`/`tick`/`priority` 是 trait 方法（签名冻结，一字不改），非自由函数——归入「一、调度核心」节末表。
- **维护合同**：改 `sched/src/` 任何 `pub fn` 签名或删除/新增 → 同步本文对应条目并升版本号（文件名 + 抬头双标），`docs/索引.md` 标签列同步。

---

## 异构控制面（v1.28.23–24 增量）

### 平台 CPU 描述与上线顺序

`kernel/src/platform_cpu.rs` 从同一份 DTB 提取处理器表、频段与早期分级参数，原始字节不随调度器常驻。`dtbface::cpus` 最多 32 个 CPU 节点（包括禁用者），逻辑槽 0 是启动核，其余启用节点按文档顺序编号。`CpuMap::cluster_members` 是 32 位**文档序**位图，不是可调度位图。GICv2 读本地接口位；virt GICv3 从 redistributor 的 TYPER 找到硬件帧，SGI 按完整亲和域分组。没有 RSS 支持时不截断 Aff0≥16 的目的核。最终上线以心跳与实际身份为准。

无 DT 的默认 virt 由 GICv2 `GICD_TYPER.CPUNumber` 或 GICv3 `GICR_TYPER` 的亲和号、Last 与 VLPIS 步长确定候选范围，最大 32 个逻辑槽。单核不发 CPU_ON。已安装的 DT 路由优先，枚举结果从不直接当作在线集合。

ARM virt 的 PSCI 启动在第一次内存写入前检查上下文标记与逻辑槽号。副核各自使用 128 B 报告与已有 16 KiB 栈的物理地址，开 MMU 后切回同槽高半地址。主核只在 HB1 发布后读取报告；HB2 表示本地中断接收端已就绪，不等于调度许可。主核先写在场标记、发布在线位，再通过邮箱放行。心跳超时或身份不符时该槽终止，迟到者不进入调度环，也不阻止尝试后续槽。这不等价于固件 CPU_OFF 或同槽重试。

`python3 -B tools/probe-arm-late.py` 在临时 HAL 副本注入两次迟到，分别以 GICv2、GICv3 验证 CPU1 延迟到 CPU3 完成 HB1 后才写报告、CPU2 错过 HB2，最终在线位图为 `0x19`，CPU3、4 收到两类 SGI；不更改正常内核的等待上限。

`sched::boot_smt_peers` 在关 IRQ 的启动窗口检查并安装同胞图。`sched::smt_siblings(cpu)` 返回排除自身的当前可投放同胞。`plan_parallel` 空输入采用平台关系，显式输入增补而不覆盖。不要根据 LLC 或连续编号推断 SMT。

[OPP 解析器](../dtbface/src/cpus/opp.rs) 支持至多四个物理频域，每域 16 个频点。仅 `opp-shared` 合并调频域。顶端容量根据全体有效 CPU 的 `capacity-dmips-mhz × fmax_khz` 归一化；未提供频段时仅比较完整的 DMIPS 表。功率读取 `opp-microwatt` 或按单电源电压和动态系数估算。未识别的硬件 bin、不完整或冲突表，不向 PM 提交部分模型。`unsafe em::boot_clear` 清理自测域，需在副核启动前；原生对称 virt 没有 OPP 时使用既有占位表。此接口不是电压调节或硬件写频驱动。

运行 `python3 -B tools/probe-arm-dt.py <kernel>` 验证原生 17/32 核与注入的单核（`solo`：1 在线核带 OPP/空闲表——`slots=1 opp_domains=1 smt_threads=0`、`EASDT big==little`）、重排、禁用、异构、损坏表、DT 电池（`battery` case：`caps battery_mwh=3500`）与 DT 空闲状态进注册表并驱动选档（合成表按簇给不同 `cpu-idle-states`：`CPU-DT idle_states=2 groups=2 mask=12|192`（启动核簇进全局表、顶容量簇按核掩码注册簇表），`IDLEDT ok n=3 d3ms=2 ps1=1048576`——3 ms 定时器选 cluster-sleep、深度 1 的 power_state 是 DT 的 `arm,psci-suspend-param` 原值；`IDLEDT cluster cpu=<top> n=2 d3ms=1 ps1=1073741825`——大核核经同一取表口看到自己簇的表）与 EAS 真拓扑放置（合成异构表带 `opt/berry/easdt` 键：`EASDT ok big=<cpu>/<cap> mid=<cpu>/<cap> little=<cpu>/<cap> burst=<cpu>/<cap>`——重活落最高容量域、中等活（400）落放得下的最小域、轻活从大核 prev 迁到最低容量域、同一 400 带延迟敏感+epp_perf 回顶域；合成 EM 功耗随域平方（线性无能量梯度、与 prev 平局）；无 EM `EASDT skip`）；`--lockdep` 对应带锁检查的内核。测试里的容量与 SMT 为固件描述，不是物理测量。原生核容量按 `-cpu cortex-a72` 的 MIDR 表对拍（750、占位域 Big 档）；`QEMU_ACCEL=tcg` 可强制 TCG（2026-12-23 已用 `PROBE_CASES=solo,sparse,battery QEMU_ACCEL=tcg QEMU_PROBE_TIMEOUT=300` 交叉验过 solo/sparse/battery：per-cluster 行与 hvf 逐字同），`QEMU_PROBE_TIMEOUT`（TCG 整靴 300 级）、`PROBE_CASES=sparse,battery,…`、`PROBE_DUMP=<path>` 可调。

### `berry_sched::plan_parallel(affinity, siblings, work, grain, max_workers, mode) -> parallel::Plan`

按 `Online ∩ affinity − reserved` 取候选，用同一次 CPU 画像计算有效容量和不变工作量。`siblings` 是逻辑 CPU 索引的 SMT 同胞位图，不是 LLC 掩码；未知传 `&[]`。空掩码表示没有可投递对象。`Plan::range(cpu)` 为左闭右开区间；未选中或越界为空。`grain` 为最小片长，整批较小时只切一片。批量为 0 或 `max_workers=0` 时不投递。`Burst` 优先独立核，再按折减权重考虑 SMT；`Balanced` 跳过已用物理核的同胞与余量很小的核；`Saver` 只选一个。热严重、储备电量或 AOD 等状态可收紧请求。

`plan_parallel` 和超时唤醒批次按物理频域上限折算可用容量：取热压后容量与 `原始容量 × 本域限频比例` 的较小值，同一热帽不重复扣减。每批每性能层读取一次聚合票，使用各域自己的 `fmax`，无 EM 时保留平台容量。短时空闲低频不等于长期频率上限。同一规则用于 EAS v2 唤醒、队列负载均衡、排空迁移、PI 失配判定与偷取前的双核容量复核。运行中检查只查本核所属域，运行记账仍按已应用频率。限频后原本等容的两核可能不再适用对称快路径；解除限制后空闲旧归属可恢复优先。容量为线性 Q10 估计，不代表实测吞吐；首次放置进入 spawn-EAS 时，以 EM 顶容量和当前可用容量取小判过载，并要求核的剩余容量容纳新任务估计量。策略偏好指向的核也要通过保留核和容量检查。若无候选，返回 None 让常规负载均衡接手，而非拒绝创建任务。首次放置与 EAS v2 唤醒的前后能耗均使用同一份频率约束快照。域离线过滤时同步压紧域与 kHz 上限。评分按不超过上限的最高 OPP 封顶，低于最低点时按最低点近似；DSU 档差也只计到此上限。候选资格仍按连续的 Q10 容量判断，不将离散功耗点当作硬件吞吐承诺。

EAS v2 对称快路径按候选位一次检查有效容量并记录最低负载，零容量及保留位不参与。仅当有效核等容时采用结果：空闲原归属优先，否则先比负载，同载依次偏好原归属、空闲核、低编号。发现容量不同即转入异构评分。

EAS v2 严格适配阶段只在域内发现首个可行候选时统计一次背景负载、峰值、原 OPP 和电源轨空闲状态。保留核只贡献背景，不参与候选。每个候选的增量按新旧工作量之差折算；同分保留原归属。统计只在当次选核内有效，不跨唤醒复用。过载回退按域遍历候选位，访存型任务同一轮记录全域和非 Prime 最优项。只有存在仍有余量的可用 Big/Mid 才避开 Prime。依次比较剩余容量、原归属、有效容量，再按域序和域内低编号打破平局。

`plan_parallel` 在候选容量相同且非零余量一致时省去逐核重复排名。有同胞时按低编号一次筛选独立核，双向检查单向边；Balanced 不追加同胞，Burst 在独立核不足时再按编号补选，追加权重折半且至少为一，随后仍检查最小粒度。全忙、单发或小批次不等权仍走原判序。异构非省电批次有非零余量、候选数及可派发上限均至少 8 时，按余量、容量降序和编号升序一次排序；先选独立核，再按同一顺序为 Burst 补入被推迟的同胞。Balanced 在异构尾部裁剪前检查少一核的连续算力上界：即使去掉最慢核也赶不上原完成时间时，直接保留原分片。恰好相等仍进行逐核整数检查。加权分片裁剪时，份额不足 `grain` 的核按权重升序一次排序处理，不再每轮重搜最慢核；权重相同时低编号先被固定，与原逐轮判序一致。固定慢核后其余份额只会更不足，故提前退出条件不变。比例分配后不足一行的余量按"下一行完成最早"逐行分配，平局低编号；余量 ≤ 活跃核数 − 1，每行线性扫描，总比较上界 32×31，对 no_std 内核属可接受常数，不引入堆或排序。等权输出按低编号顺序取核，使用商余进位生成 `floor(work × k / keep)` 边界；Balanced 在相同整数最长分片下保留最少核数，Saver 单发，Burst 受最小粒度和调用方上限约束。

`partition` 的契约不变量（与实现分离，由 4096 组随机输入的性质测试守护）：①输出核集 ⊆ 输入；②至少保留一个核；③`ends` 单调不减；④被剔除核分片为 0；⑤分片总和恰等于 `work`；⑥活跃核至少 1 行，且当 `grain × live ≤ work` 时活跃核至少 `grain`；⑦每核分片与 `work × w / sum` 的偏差不超过 `grain × live + live`（固定慢核让剩余核多承担的上界）。输入契约：权重为 spare capacity（≤ 1024），`grain ≤ work`，`g × sum` 与 `work × w` 不溢 u64。

Balanced 模式的"最晚完成时间"按 `len / weight` 交叉比较（`a.len × b.weight > b.len × a.weight`），不是按行数——行数相同时高权重核完成得更快。自洽性契约（由 2048 组场景的穷举性质测试守护）：①去掉任一已选核，完成时间不缩短；②加回任一被排除核，完成时间不延长；③没有任何子集能在相同完成时间下用更少的核。这三条不依赖外部参考模型，只用 `plan()` 对不同 `allowed` 的独立调用。

Saver 恒单工作者，三级判序（由 8192 组场景的规则对照测试守护，测试把规则直接翻译成独立排序）：①全忙（`peak == 0`）时有负载数据的核优先，同则高容量；②轻载（`spare × 2 ≥ cap`）时小容量优先，同则大余量；③拥挤（`spare × 2 < cap`）时大余量优先，同则小容量。平局低编号。等权（cap 与 spare 全同）时走 `equal_plan` 快速路径，`keep = 1`，所有核等价，契约是选最低编号（由 12288 组场景守护，含 CPU31 最高位）。

Burst 对 Balanced 的支配性（由 9216 组场景的性质测试守护，含单向 SMT 边）：①Burst 核集 ⊇ Balanced 核集——无尾部裁剪，至少选 Balanced 选的全部核；②Burst 完成时间 ≤ Balanced——多核不会更慢。两条只用 `plan()` 对不同 `mode` 的独立调用，不依赖 Burst 内部判序。

省电单发不预支未来升频收益。`plan_parallel` 取不变工作量与 `duty × 有效容量 / 1024` 的较大值计忙，再对剩余余量计算 SMT 竞争。若存在至少半数容量空闲的候选，优先选择其中较小的核；全部不足半数时改选剩余量最大的核，余量相同再选小核。全无余量时优先有负载数据的高容量核以保证进展。此规则只改变本批派发，不下调或放开现有热帽，不扩张亲和集。

`with_peer_pressure` 把 SMT 同胞的占空比折算成本核的额外忙碌：`shared = max(1, free × 1024 / (1024 + Σ peer_duty))`，返回 `capacity − shared`。契约（由 cap × busy × peer_duty 穷举测试守护）：peer 有压力时返回值 ∈ [busy, capacity)——只会更忙，不会凭空变闲，且至少扣 1 单位，保证 `plan()` 不会把有同胞压力的核当满余量核；`busy ≥ capacity`、peer 无压力或 `peers` 只含自身位时原样返回。

限频来源变化时，每个有在线成员的物理域按本域当前最大算力需求重新选 OPP，并取当前全部上限与本域最高频率的最小值。放宽限制时无需等待下一次 tick 才更新活跃目标。无需求时只收紧旧请求，不因撤帽创造新提升。模拟平台的应用频率、调度请求与物理传感器测量是不同口径。

`finish_cpu_offline` 成功清除在线位和本核需求后，先释放 RQ/REAPQ，再在该性能层的编程门内复核在线状态，按剩余成员重新计算受影响物理域的目标。排空中仍计入运行需求。最后一个成员离线时清空域目标与应用频率，不清能耗历史和限频来源；重新上线时不复活旧任务请求。

空闲降档遇到同层编程门竞争，或取门后发现频率帽、在线集合或同域需求已变化时，零需求槽以一次条件更新保留 `NEEDS_EVAL`。该标记不计入算力与访存停顿。下次正常 idle 或调度评估按最新需求重算，不补发旧频点，不在 tick 阻塞，也不为此单独唤醒深睡核心。若后续没有评估机会，实际降档仍可能推迟。

`cpu_util` 返回 0..1024 的占空比，不是硬件算力。处于 masked-WFI 等待时，已结清运行账且占空比非零的核心发布起点和基值，远端按经过的完整 10 ms 窗口投影空闲衰减。查询不写回 EWMA，不发 IPI 或定时唤醒；活跃核直接读账。等待结束时由本核在开放 IRQ 前结算，读者发现等待状态改变时回读已结算值。无运行账的短暂重查不额外消耗衰减窗口；有运行账的片段仍在入睡前结清。该读数供选核和 PM 使用，不替代在线代际、运行队列和实际频率检查。

`plan_parallel` 将观测范围和派发范围分开。亲和集外、保留或排空中的同胞线程仍会争用执行单元，采样其 EWMA 占空比但不向其派发；已下线的历史值不参与。`parallel::with_peer_pressure` 仅把候选的可用余量乘以 `1024 / (1024 + Σ同胞占空比)`，保留至少一个正余量单位，不写回全局利用率。它是并行批次的争用估计，不是硬件吞吐计数器，也不改变通用任务的亲和或优先级。

在静态余量模型下，`grain` 是最小合法工作量，不是为每个核额外增加的固定份额。异构候选中，如果其它核在最慢核完成最小片的时间内已经能覆盖全部工作，可以不唤醒该核。其余按比例分配整数行，只有比例份额不足的核需要保底，余行优先交给下一行完成最早的核。Burst 维持等权切分边界。Balanced 在已筛选的工作核内，先确定最晚完成时间，再用尽量少的工作核保持该时间。等权时先算最长分片，再向上取整求所需核数；异构时按余量从大到小累加该时间内能处理的整数行数，并对保留核重新分片。这里假定每行代价相同，不包含缓存失效、实际唤醒延迟和内存带宽竞争；不代表真机耗时。

内核调用者仍需在实际入队时核对目标 RQ 和生命周期代际；计划不是所有权。**生产状态**：截至本版，`plan_parallel` 的调用方只有 `kernel::ktest`（含 `balface::parallel` 的参考模型对照与契约性质测试），不在任何运行时热路径上；x86 `pvh-smp` 直接用更底层的 `parallel::plan()`。本入口的优化与验证是为第一个生产调用方准备的。对于不参加调度的执行器，直接用 `berry_sched::parallel::plan(allowed, capacity, busy, siblings, work, grain, max_workers, mode)`，自行保证 `allowed` 是已就绪的执行器。x86 `pvh-smp` 在 [双任务协作队列](../arch/x86_64/src/pvh_smp/runq.rs) 上反复投递五批矩阵行，以 2:1 行配额让出、恢复和回收独立内核栈，见 [工作实现](../arch/x86_64/src/pvh_smp/work.rs) 与 [硬件中断对拍](../tools/probe-x86-smp.py)。AP **没有**成为通用任务调度核，默认 PVH 与 EFI 均不启用此探针。

**热路径审计记录**（`tools/callers.py` 确认生产状态后逐个评估；"不动"指收益不足以抵消契约改动，非遗漏）：`place()` 保留掩码读一次复用（已合并）；`snapshot_peer_loads` 每核两次 Relaxed 原子读加一次 HAL 快照——已是最低开销；`try_steal_one` 循环内 `try_steal_one_from` 重复 `cpu_phase` 检查——只在空闲时调用且首个源核多数命中，拆层涉及三个调用方契约，不动；`on_irq_tick` 的 `preempt_count()` 重读——已逐个确认 7691 行到 7747 行之间的 `stuck_poll`/`watchdog_poll`/`sweep_expired`/`expire_timeouts`/`retighten_wake_src` 均不写 preempt 计数（`sched.rs` 内 `preempt_disable/enable` 的调用方只有 `print_window_enter/exit`，传递三层不可达），重读与首读恒同值；但它是原作者针对 PRINT_LOCK 窗的防御（G43），且只在 `expired` 为真的那一拍才求值，频率低，保留。

**`cpu_id()` 单读规则**：`hal::smp::cpu_id()` 内含 `read_volatile`，编译器不做 CSE；但在 IRQ 屏蔽窗内（`PSTATE.I=1`）本核不迁移，`tpidr_el1` 在整个窗口内恒定——函数入口读一次存 `me`，函数体内（含 RQ 锁进出、切换统计、park 入口）一律复用，不得重读。已按此规则合并：`on_irq_tick_inner`（5→1）、`try_preempt`（3→1）、`block_current`（4→1，调用方契约 IRQ 屏蔽）、`yield_now_impl`（3→1，入口自 `disable_irq`）、`idle_loop`（6→2，SMP/UP 互斥分支各一次）、`park_prepare_idle`、`park_recheck`、`departed_store`、`reap_yield_due_now`、`reap_pending_here`（各 2→1）。`switch_away_forever_with` 的两处读在不同 `match` 臂且 park 臂以 `halt()` 终止，不在同次执行，不合并。IRQ 开启窗内（如可被抢占的 SVC 路径）**不适用**此规则。

**全局掩码读的评估**：`schedulable_cpu_mask()` 原为 O(在线核数) 扫描——`online_cpu_mask()` 单次 Acquire 读后，对每个在线核再读一次 `CPU_PHASE[cpu]`。**aarch64 已 O(1) 化**：新增 `SCHEDULABLE_CPU_MASK` 原子量，与 `ONLINE_CPU_MASK` 分离（后者含 Draining，前者不含），在全部 phase 转换点同窗维护——`publish_cpu_online`/`republish_cpu_online` CAS 成功后 `fetch_or`，`begin_cpu_offline` CAS 成功后 `fetch_and !`，`set_online_mask` 批量 `store(mask)`；`mark_cpu_quiesced`/`finish_cpu_offline` 转换时该位已在 Draining 时清掉，无需操作。不同核同时转换时 `fetch_or`/`fetch_and` 对不同位 RMW，原子性由指令保证。一致性由 `hal::smp::schedulable_mask_consistency_kt()` 探针守护（O(1) 缓存 vs O(N) 扫描逐位比较），ktest 在 publish、set_online_mask、热插拔四步（begin/mark/finish/republish）后各断言一次。**x86_64-hal 不做 O(1) 化**：它的 raw online mask 来自 `TOPOLOGY_HOOK` 函数指针（每次 `raw_online_mask()` 调一次外部回调），另有 `FORCED_OFFLINE` 覆盖位和 `set_phase_kt` fixture——HAL 不知道 hook 返回值何时变化，缓存无法与真源同窗；要 O(1) 化必须改 hook 契约（让 HAL 在 mask 变化时收到通知），改动面比 ARM 大一个量级，且 x86 `pvh-smp` 是协作式双任务队列、`schedulable_cpu_mask()` 调用频率远低于 ARM。

`reap_target_cpu_mask()`（13 个生产调用方）同模式 O(1) 化：新增 `REAP_TARGET_CPU_MASK`（Online ∪ Draining），与 `SCHEDULABLE_CPU_MASK` 同窗维护，唯一差异在 Draining——`begin_cpu_offline` 清 schedulable 但保留 reap_target（Draining 核仍可排水），`mark_cpu_quiesced` 才清 reap_target。一致性探针 `reap_target_mask_consistency_kt()` 与 schedulable 的同形；ktest 在热插拔四步后同时断言两个位图，并显式钉住 `begin_cpu_offline` 之后的分裂态：`schedulable & (1<<31) == 0` 且 `reap_target & (1<<31) != 0`。`drain_ready_owned` 循环内每搬一个任务重读 `schedulable_cpu_mask()` 是**故意**的：IRQ 屏蔽不阻止其他核下线——O(1) 化后此重读代价已可忽略。

**排查完整性**：`sched/src` 全部文件（`sched.rs`/`class.rs`/`runqueue.rs`/`policy.rs`/`util.rs`/`dvfs.rs`/`em.rs`/`stuck.rs`/`frame_token.rs`/`stats.rs`）已按三类模式穷尽——①同函数多次 `cpu_id()`（IRQ 屏蔽窗内合并，10 处）；②同函数多次全局掩码读（`place()` 保留掩码合并，其余为故意防御重读）；③O(N) 掩码扫描（`schedulable`/`reap_target` 在 aarch64 已 O(1) 化，x86 因 hook 契约不做）。`kernel/src`（非 ktest）无同函数重复读。`arch/aarch64/src` 全部文件（`gic.rs`/`kern_lock.rs`/`smp.rs`/`timer.rs`/`tlbshoot.rs` 等）已扫：`send_sgi` 的两处 `cpu_id()` 在互斥 `match` 臂、`with_print_lock` 的 `daif_raw()` 是 debug_assert 入口快照、`wait_secs` 的 `cntvct()` 是轮询——三处均非重复。`arch/x86_64-hal` 只有两个 O(N) 扫描（`schedulable`/`reap_target`，与 ARM 同构），`pvh-smp` 核数 ≤ 2、N=2，不改 hook 契约。剩余候选均属"重构换常数因子"或"需真机测量"，不在阅读确认范围内。

**公开函数生产状态全扫**（`sched.rs`/`balface/lib.rs`/`parallel.rs`/`em.rs`/`dvfs.rs` 共 262 个 `pub fn`，人工核对后分类）：①**函数族包装**——`place_route_multi_llc_cap`/`pull_peer_multi_llc_cap`/`wake_migrate_multi_llc_cap`/`idle_steal_order` 等双核形只被测试直调，生产路径调对应 `*_online` 全域形；双核形是判序单源的宿主钉板面，不是死代码。②**`_kt` 探针族**——`rq_unlink_kt`/`sleepq_unlink`/`misfit_count_kt` 等只被 `kernel::ktest` 调用，是运行时 ktest 的直调口。③**`lib.rs` 公开 API**——`nr_online_cpus`/`set_sched_mode`/`em_domain_for_cpu`/`cpu_last_cstate`/`em_max_freq_khz`/`em_opp_power_mw`/`intent_settle_current`/`reapq_kick_epoch_mismatch_total` 经 `pub use` 导出，调用方在工具扫描目录之外或尚未出现。④**真正无调用方**——`plan_parallel`（仅 ktest）。`dvfs::account_energy_uj` 原列此处，已删除：零调用、无 ktest 覆盖、且直接加 `part.whole` 到分片 `tier_uj` 而绕过 `charge()` 的 remainder 累积——与生产路径 `charge_running` 记账口径不一致，留着是陷阱。能量记账链路：`charge_running`（`class.rs` tick/切换路径）→ `Task.energy_uj` → `syscall.rs` 汇总 → `telface` 遥测 → `berryctl` 读取，完整；只读估算用 `estimate_energy_uj`（ktest 钉板）。

`pvh-smp` 的 BSP 与每个 AP 分别读取 CPUID `0x1f` 或 `0x0b` 的 SMT 层，核对本地 xAPIC ID，按去掉线程位后的完整物理编号分组，保留插槽等高位。未获得一致拓扑证据时不猜相邻编号为同胞。`TOPO leaders` 表示每组已启动线程中的最低逻辑槽，不是在线调度位图。检测到同胞或至少 17 个逻辑线程时第三批 Balanced 以全体执行器为候选、每物理核至多取一条；第一和第五批 Burst 按首线程 1、同胞 1/2 的模型切分，第四批 Saver 只用 BSP。各核原始容量仍为 1024；以上权重不是实测性能。`tools/probe-x86-smp.py --extended` 额外核对双插槽、稀疏 APIC、缺席同胞和 32 线程的任务回执及中断序列。

### `berry_sched::em::pm_sample_v2()` 与 `0x83/12 PM_SAMPLE_V2`

`berry_sys::policy_pm_sample_v2(auth, &mut bytes)` 保持与 op=11 相同的进程权限和保留位检查，p2 必须为 156。前四字节是 `BPM2`，4..152 沿用 BPM1 的字段布局；152..156 为小端 u32 可调度核最大访存停顿请求（Q10，0..1024）。0 只表示没有附加提频请求，不能由此断言存在计数器或实测零停顿。采集与拓扑验证共用同一组 CPU epoch。`berry-power` 首次明确收到“不支持”才协商 BPM1；坏包、缺权或采样期换核不降级，也不增加额外轮询时钟。

内核 `dvfs_snapshot(tier)` 从每核同一原子字读取算力需求和停顿率。该档有有效工作时以各活跃域的最高应用频率和全局最大停顿率计算共享 DSU 建议；无有效工作该档返回 0。空闲、离线和换表撤销旧票，换表标记不计入需求。服务端另用自己的设备参数和负载计划求 DSU 建议，两者均不是物理时钟写入确认。

### `berry_sched::em::pm_sample() -> Option<PmSample>` 与 `0x83/11 PM_SAMPLE`

`berry_sys::policy_pm_sample(auth, &mut bytes)`：沿用 Process MANAGE 和 `can_grant_policy` 双门，非 AI 注入，不受 AI 写开关影响。p1 是输出地址，p2 是 152，p3/p4 为零。拓扑切换或模型不完整返回 `-EAGAIN`，长度或保留位错误返回 `-EINVAL`。旧 `0x40` 仍只读原始占空比。新服务仅在初始确认旧操作未实现时退回旧协议；缺权、坏报文或运行期暂缺样本不改用猜测的时钟域，也不续租历史频率票。

| BPM1 小端字节 | 定义 |
|---|---|
| 0..4、4..8 | ASCII `BPM1`，可投放 CPU 的 `u32` 位图 |
| 8..88 | 4 个域，每个 5 个 `u32`：成员掩码、性能层级 0..3、顶容量、最低 kHz、最高 kHz。缺席槽全零；在场掩码不重叠且刚好覆盖可投放核 |
| 88..152 | CPU0..31 的 `u16` EWMA 占空比，0..1024；掩码外为零 |

[共享编解码器](../emface/src/pm.rs) 不依赖 Rust 结构体填充。每个物理域独立求频，同档多个域取请求最大值写该档 `CAP_SRC_PM`。内核把各来源绝对帽与 **该域自己的** `fmax × 压力因子 / 1024` 取小，重上线也恢复约束。`dvfs::estimate_energy_uj` 只读估算（ktest 钉板）。调度 tick 和切出走 `charge_running`：以固定系统计数器频率为分母，将 `delta_cycles × power_mW × 1000` 的余数分别保存在任务与每核每档账本中。任务迁移时只携带自己的余数，CPU 档位余数留在原核。两种视图各自向下取整，未满 1 μJ 的尾数可能造成暂时差异；任务销毁时其不足 1 μJ 的尾数不转给别的任务。对外整数单位不变，累计值饱和，不表示实测电量。`unsafe em::boot_qemu_virt()` 只在 IRQ 屏蔽且无并发读者时清除自测临时域，登记一个对称占位域，不是硬件 OPP 发现器。

### `tier::install_motion_slot` / `tier::motion_word`

平台初始化时绑定一个永驻的 `&'static AtomicU32`，无映射时返回 0。压力换装沿用 `0x83/8`；AArch64 用户只读 vDSO `+0x40` 的单字只含格式、效果档、帧率上限和模糊许可。时钟头、`0x83/10` 完整回执与权限不变。执行端再与图形能力、用户偏好和呈现反馈取交集，见 [Berry UI SDK](BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md)。

## 一、调度核心（class.rs + sched.rs）

EEVDF+EDF 混合调度核：spawn 家族、freeze/thaw、抢占控制、SLEEPQ 睡眠/唤醒、tickless idle。

### `preempt_disable()`
> sched | 开本核禁切窗（可嵌套；须与 `preempt_enable` 严格配平）。

### `preempt_enable()`
> sched | 关本核禁切窗一层（嵌套弹一层；归零点 = 可切点）。

### `preempt_count() -> u64`
> sched | 读本核禁切计数（诊断/检查点探峰自查面）。

### `preempt_checkpoint()`
> sched | 抢占检查点（无 doc——实义：len<=1 门 + count==0 门双前置〔0ea3d11ad 机会一①/③——空探零锁零扫描零全局行触达〕+ IRQ 保存 + 计数为零时 `try_preempt`，g3-1d 真探形）。

### `preempt_checkpoint_hits() -> u64`
> sched | g3-1d：检查点真探形命中数（boot 起累计；fa ktest 尾 `ckpt=` 字段打印；机会三〔2026-11-17〕起 per-CPU 两槽求和快照——读者须 ≥/增长型，禁等值比较）。

### `print_window_enter()`
> sched | G3-1c-1：PRINT_LOCK 窗 preempt 包络对（enter/exit 槽）。

### `print_window_exit()`
> sched | 退出半（文档见 `print_window_enter`——DAIF 分诊论证在彼）。

### `set_klock_ops(ops: KlockOps)`
> sched | 安装锁原语槽（kernel main，ktest 前恰一次）。

### `svc_window(class: u8, enter: bool)` `unsafe extern "C"`
> sched | SVC 持锁窗 enter/exit 槽（arch 侧经槽调；按位集升降物理锁）。

### `assert_exit_hook_windows_closed_kt()`
> sched | 退出钩子入口断言的直调形（ktest 口；v1.24）——SVWX-K 钉它只看锁位（生产的三个调用点都在不归的退出链上，ktest 到不了；律单源 `berry_svcface::svc_hook_clean`）。

### `init()`
> sched | 初始化调度器：`current = &IDLE_TASK`（须在 `spawn`/`yield_now` 前）。

### `topo_smp_online()`
> sched | S-3b bring-up 成功后真化拓扑：`nr_cpus=2` + 双核容量。

### `topo_llc_mask(cpu: usize) -> u32`（Wave 2CS，CP-19）
> sched | 读指定 CPU 的**同 LLC 域位图**（`bit i` = CPU i 与该核共享末级缓存）。init/topo_smp_online 后 = EM 域 `cpu_mask`（v1 代理源，真机 DT/CLIDR 后换真源）∩ 在线核掩码；init 前恒 0（ktest 零漂移）；越界 CPU 恒 0。

### `set_reserved_cpu(cpu: u32)`（Wave 2CW，CP-19）
> sched | 写入**管家核保留位**（bootparams `reserved_cpu` 的内核侧落点；域外静默零动作）。boot 单线程窗内写一次，此后只读。

### `reserved_cpu() -> Option<u32>`（Wave 2CW，CP-19）
> sched | 读当前保留核下标（`None` = 无保留核 = 现行为零漂移）。

### `topo_reserved_mask() -> u32`（Wave 2CW，CP-19）
> sched | 读**保留核位图**（`bit i` = CPU i 保留给 housekeeping / advisor）。`place()` / `select_pull_peer()` / `eas_wake_pick()` 的候选集绕行判据单源。

### `spawn(entry: extern "C" fn(usize) -> !, arg: usize, name: &'static [u8])`
> sched | 生成一个内核线程：分配 16KiB 栈 + 接线 + 入 runqueue（无地址空间）。

### `spawn_as_spread(entry: extern "C" fn(usize) -> !, arg: usize, name: &'static [u8], ttbr0: usize, asid: u16)`
> sched | 同 `spawn`，但挂地址空间（2b-2）：`ttbr0` 页表 PA + `asid`（0/0 = 无 AS）。

### `spawn_as(entry: extern "C" fn(usize) -> !, arg: usize, name: &'static [u8], ttbr0: usize, asid: u16)`
> sched | 同 `spawn_as_spread`（无 doc；落 `new_kernel_with_as` + place 入环）。

### `spawn_with(entry: extern "C" fn(usize) -> !, arg: usize, name: &'static [u8], prio: i32)`
> sched | 同 `spawn`，但带基础优先级（4-3b PI 验收：高优 client 的捐赠源）。

### `spawn_with_tag(entry: extern "C" fn(usize) -> !, arg: usize, name: &'static [u8], prio: i32, tag: usize)`
> sched | 同 `spawn_with`，但挂内核侧私有 handle 表 tag（4-5 前置：常驻内核服务）。

### `spawn_intent(entry: extern "C" fn(usize) -> !, arg: usize, name: &'static [u8], intent: u8)`
> sched | 同 `spawn`，但带声明档（4-3c intent 验收：借入/拒借的档位差源）。

### `spawn_user(entry_va: usize, arg: usize, sp0_va: usize, name: &'static [u8], ttbr0: usize, asid: u16, proc_tag: usize)`
> sched | 生成一个用户线程（2b-4 首个 EL0）：内核栈 + `new_user` 上下文。

### `spawn_user_env(entry_va: usize, arg: usize, env: usize, sp0_va: usize, name: &'static [u8], ttbr0: usize, asid: u16, proc_tag: usize)`
> sched | 同 `spawn_user` 但入口带第二参（x1 = boot env 旗标面——06 号修窗件 1 后半：内核 boot 期消费的 fw_cfg 键值随 spawn 递 EL0 服务，零新 ABI/零句柄槽位重排；现役消费者 = svcmgr demo-face 门）。旗标位定义归内核 crate（语义层 `USER_ENV_*` 常量镜像）。

### `try_prepare_user(entry_va: usize, arg: usize, arg1: usize, tls: [usize; 4], sp0_va: usize, name: &'static [u8], ttbr0: usize, asid: u16, proc_tag: usize, pinned: usize, thread_key: usize, spread: bool) -> Option<usize>`
> sched | 同 `spawn_user` 但 try 化（3b3 审查 H2）：栈/TCB 任一 OOM 返 None（v1.7：签名扩 `arg1` 第二参——`spawn_user_env` 同批；v1.21：签名扩 `tls: [usize; 4]` 第四参——TLS 寄存器协议刀 ca8e1a1b8〔2026-11-22 经 #728 入轨〕，装载侧 PT_TLS 自描述四元组 vaddr/filesz/memsz/align 递入 `Task::try_new_user_with_as`，位置在 `arg1` 与 `sp0_va` 之间；v1.20 升版窗〔2026-11-23〕该笔已在树而漏迁，本版补齐）。

### `enqueue_prepared_user(task_ptr: usize)` `unsafe`
> sched | 把 `try_prepare_user` 产出的已初始化任务入环（调用侧须完成一切登记）。

### `try_spawn_user(entry_va: usize, arg: usize, arg1: usize, tls: [usize; 4], sp0_va: usize, name: &'static [u8], ttbr0: usize, asid: u16, proc_tag: usize, pinned: usize, thread_key: usize, spread: bool) -> Option<usize>`
> sched | try 面 spawn_user 全流程（无 doc；prepare + enqueue 合一；v1.7：签名扩 `arg1` 第二参；v1.21：签名扩 `tls: [usize; 4]` 第四参——同 `try_prepare_user` 本批，计数不动）。

### `current_tag() -> usize`
> sched | 当前任务的进程标签（3-4a per-process handle 表派发用）。

### `current_pinned() -> usize`
> sched | 当前任务钉住的 Process 对象键（C-4b `process_terminate` 自杀判别用）。

### `current_thread_key() -> usize`
> sched | 当前任务的 thread_key（S3-b 线程级 freeze 自冻判别用）。

### `current_deadline_state() -> (u64, u64)`
> sched | 1.1/v1.2：当前任务的运行时 deadline 状态（sched_getattr 自查面消费）。

### `freeze_precheck_by_pinned(pinned: usize) -> bool`
> sched | 1.1/S3-a：冻结前置谓词——按钉住键扫描，任一任务命中即返 false。

### `freeze_by_pinned(pinned: usize) -> usize`
> sched | 1.1/S3-a：按钉住键冻结该进程全部任务（SLEEPQ + 双 RQ 扫描）。

### `thaw_by_pinned(pinned: usize)`
> sched | 1.1/S3-a：按钉住键解冻（SuspendToken Drop 路径调用）。

### `freeze_precheck_by_thread(thread_key: usize) -> bool`
> sched | 1.1/S3-b：按 thread_key 冻结前置谓词（单线程版）。

### `freeze_by_thread(thread_key: usize) -> usize`
> sched | 1.1/S3-b：按 thread_key 冻结单任务（返回冻结数 0/1）。

### `thaw_by_thread(thread_key: usize)`
> sched | 1.1/S3-b：按 thread_key 解冻。

### `kill_all_tasks_by_pinned(pinned: usize, code: i32) -> Option<(&'static [u8], usize)>` `unsafe`
> sched | C-4b `process_terminate`/T-1 `process_exit`：按钉住键杀全任务（返回名 + 数）。

### `intent_snapshot_current(now_ns: u64) -> Option<(MsgIntent, SnapOut)>`
> sched | 4-3c：send 侧 intent 快照（syscall 层调用；语义在 `crate::intent`）。

### `intent_settle_current(m: MsgIntent, opt_out: bool, now_ns: u64) -> Option<SettleOut>`
> sched | 4-3c：recv 侧 intent 结算（旧面——W3-Q6 前 9 个调用点零改动；实现在 `intent_settle_current_ext`）。

### `intent_settle_current_ext(m: MsgIntent, opt_out: bool, now_ns: u64) -> Option<(SettleOut, u8, u8)>`
> sched | 4-3c：recv 侧 intent 结算 slowpath 本体（语义在 `crate::intent`）；CURRENT 无效 → `None`（消息照常投递，不结算不记遥测）；W3-Q6 起结算后附 `(declared, effective)` 双档读出——`intent_settle_note` 的档位直方/通胀计数源（单源 `berry_itally`）。

### `yield_now()`
> sched | 协作让出：切到 `pick_next` 选出的下一个任务（若有且非自己）。

### `yield_now_keep_irq()`
> sched | SVC 0x3F 专用协作让出：同舞蹈但出口保持 IRQ 屏蔽。

### `exit_current() -> !`
> sched | 当前任务退出：出 runqueue + 切到下一个（或 idle）。永不返回。

### `exit_current_with(code: i32) -> !`
> sched | 当前任务带退出码退出（Plan B v0.5：`process_exit`/`thread_exit` 的底座）。

### `user_fault_exit() -> !` `unsafe extern "C"`
> sched | 当前用户任务因致命故障被杀（HAL `exception_sync_el0` 经槽调；只死自己）。

### `set_exit_hook(f: unsafe extern "C" fn(pinned: usize, thread_key: usize, code: i32))`
> sched | 注册任务退出钩子（`内核` crate 语义层 boot 期调用）。

### `set_reap_post_hook(f: fn())`
> sched | 注册 REAP 后处理钩子（kernel 语义层 boot 期调用，EXIT_HOOK 同模式；P2-2 退出异步化——pending ht-drain 队列排水入口）。

### `set_reap_pending_hook(f: fn() -> bool)`
> sched | 注册 REAP 待办钩子（kernel 语义层 boot 期调用，[`set_reap_post_hook`](#set_reap_post_hookf-fn) 同模式；签名 `fn() -> bool`——返真 = 句柄排水队列有待办）。回收排水刀（v1.23）：`on_irq_tick` 片燃尽拍的回收让点判据与派发返回处的回环重查经它问内核——中断语境只做一次原子读，未注册视为无待办。

### `reap_drain()`
> sched | 回收退出任务的 Task Box + 内核栈（16KiB/个；idle_loop 稳态与 yield 切回尾调）。P2-2 起尾部（REAPQ 锁窗外）追调 [`REAP 后处理钩子`](#set_reap_post_hookf-fn)（未注册空过；空门支照调）。v1.23 起只排**本核槽**（REAPQ 每核一份）——调用面 = CPU0 `idle_loop` 环顶、副核 `park_recheck` 环顶、各核 `yield_now` 切回尾、CPU0 的 `on_irq_tick` 入口。

### `switches() -> u64`
> sched | 总切换数（含 park 事件；金丝雀 `switches=` 行口径；机会三〔2026-11-17〕起 per-CPU 两槽求和快照——读者须 ≥/增长型，禁等值比较）。

### `switches_tt() -> u64`
> sched | 任务↔任务切换数（遥测环分母——G1.5 断言比较面；机会三〔2026-11-17〕起 per-CPU 两槽求和快照，与 telemetry 两环求和对称）。两槽 Acquire 读：G1.5 的读点先读本口、后读环计数（遥测环分子先行律，v1.27）。

### `note_switch_kt(prev: *mut Task, next: *mut Task, kind: SwitchKind)` `unsafe`
> sched | 切换发射点 `note_switch` 的直调形（ktest 口；v1.27）——走一遍运行账、钩子与分母自增，返回发射点刚返回那一刻的本核分母计数，随后把计数还原（探针钩子不写环，分母不留账）。钉遥测环分子先行律：钩子在场时分母须在钩子返回之后才加（写点先写环、后计分母）。前提：IRQ 屏蔽；两枚手搭盒有效且地址稳定；调用前后自行装、卸切换钩子；只在 ktest 调。

### `set_switch_hook(hook: Option<SwitchHook>)`
> sched | 注册/注销切换钩子。仅 boot 期（IRQ 屏蔽、首个切换发生前）调用。

### `set_wake_hook(hook: Option<WakeHook>)`
> sched | 注册/注销唤醒钩子。仅 boot 期（IRQ 屏蔽、首个切换发生前）调用。

### `wake_stamp_take() -> u64`
> sched | 取走当前任务的唤醒时刻戳（G3-4 bench-lat run 侧读点；无戳 → 0）。

### `set_sleepq_hook(hook: Option<SleepqHook>)`
> sched | 注册/注销 SLEEPQ 变更钩子。仅 boot 期（IRQ 屏蔽、首个切换前）调用。

### `set_lb_match(f: Option<fn(key: usize) -> bool>)`
> sched | 注册 LB 子任务判别（仅 boot 期 lb gate 块调用；键 = `thread_key`）。

### `lb_stats() -> (u64, u64, u64)`
> sched | LB 统计快照（`(c0, c1, st1)`）——lb_master 在 klock 包络内调。

### `set_fleet_cpu(cpu: Option<usize>)`
> sched | 门控舰队的放置目标：`Some(cpu)` = 此后过了 place() 前四条律的任务（可铺核 ∧ 有地址空间 ∧ `pinned != 0` ∧ 双核形态）经 place() 恒落该核，不问 EAS、不看深度失衡判据；`None` = 清除（恢复放置启发式）。`cpu` 须小于 `berry_balface::PERCPU_SLOTS`（Wave 2CC 起全域槽宽升 32——现役双核直索引零漂移），越域即 panic（常开断言——本函数只有门控 master 调，生产不调）。不受它影响的任务：不可铺核的（process 根、无表内核任务）与 `pinned == 0` 的——它们在 place() 的前四条律里就回了家核。这是一个全局单槽，没有属主：同一靴至多一个 master 置位。窗口已经开着时再置位即 panic（常开断言）——两个 master 的窗口要是交错，后进的那个红在置位这一行上，不会悄悄盖掉先来的目标、再被先来的收尾清掉。

### `fleet_hits(origin: usize, cpu: usize) -> usize`
> sched | 舰队放置目标的累计采纳数（配 `set_fleet_cpu`）：从核 `origin` 发起的放置里，被核 `cpu` 采纳的次数。master 起舰队前后各读一次自己所在核那一行的两个核——对核的差值不小于写者数（目标被读到并采纳），本核的差值为零。两个下标的核域都是 `PERCPU_SLOTS`。

### `pi_recompute_needed() -> bool`
> sched | PI 全图重推门控：双零（`PI_DERIVED_WAITERS`/`PI_BOOSTED_SLEEPERS` 均 0）⇒ 队上既无 donor 可能也无待清 boost，重推整体跳过（daa5ef7e，常态零捐赠 O(n²)→2 原子读；消费者 = `kernel/src/pi.rs::recompute_locked`）。

### `pi_boost_recount(n: u32)`
> sched | 重推尾部重数回写（`PI_BOOSTED_SLEEPERS` 第三收口点）：全图重推写完在队者 `pi_inherited` 后重数非零个数回写；仅 SQ 窗内调用（daa5ef7e）。

### `pi_derived_recount(n: u32)`
> sched | 重推尾趟重登计数 ①（[`PI_DERIVED_WAITERS`] 第三收口点扩展——W3-Q94 刀 a，267a793d2）：清零趟 + 传播趟跑完后逐睡眠者按**入队同款判据**（keyroute 单源：真键 ∧ 派生位 ∧ d_eff>0，d_eff = max(prio_effective, pi_inherited)——此刻 pi_inherited 已是本轮终值）重数回写。价值 = 配对安全：入队 d_eff=0 未入账、睡眠中被传播抬 pi 的睡眠者在此补登——「欠账必补」消灭出队误减 ①的下溢面（计数只可能短暂虚高至下一趟重推，门常开方向劣化 = 性能损失非正确性损失——与 ② recount 同款）。仅 SQ 窗内调用（重推本体所在窗）。v1.15 随迁〔267a793d2〕。

### `sq_lock() -> bool`
> sched | 取 SLEEPQ 锁（含持有位记账）；pub 供 kernel 侧 fastpath 义务④跨窗。

### `sq_is_held() -> bool`
> sched | 查询当前任务/执行流是否已持有 SLEEPQ 锁（只读 held_locks 位 `HELD_SQ`；CURRENT 空窗恒 false）——kernel 侧跨层析构路径锁序判别面（channel.rs/process.rs `!kl_held() || sq_is_held()` 两消费点）。v1.20 随迁〔01a194159 w38 F1 保命批〕。

### `sq_unlock(phys: bool)`
> sched | 放 SLEEPQ 锁（先清位后放——位与锁恒同窗）。

### `block_current(obj: usize, signals: u64, deadline_vct: u64) -> WakeReason`
> sched | 受控睡眠（4-0）：当前任务挂 SLEEPQ 等「`obj` 上与 `signals` 相交的信号/超时」。

### `wake_matching(obj: usize, set_signals: u64) -> usize`
> sched | 条件方唤醒（4-0）：摘除所有「`wait_obj == obj` 且请求位相交」的睡眠者。

### `wake_matching_locked(obj: usize, set_signals: u64) -> usize`
> sched | `wake_matching` 的持窗版（IRQ 生产者消费；须已持 SLEEPQ 锁）。

### `find_single_waiter(obj: usize, signals: u64) -> Option<NonNull<Task>>`
> sched | 4-4 fastpath 检查链的 SLEEPQ 侧：找睡单一对象 `obj` 等相交信号的唯一睡眠者。

### `find_single_waiter_locked(obj: usize, signals: u64) -> Option<NonNull<Task>>`
> sched | `find_single_waiter` 的持窗版：须已持 SLEEPQ 锁且整段窗内调用。

### `fast_wake_locked(t: NonNull<Task>)` `unsafe`
> sched | 4-4 fastpath 定点唤醒：唤醒同窗 `find_single_waiter_locked` 找到的唯一睡眠者。

### `try_preempt() -> bool`
> sched | 4-4 直切点（§7「直切投递」，seL4 direct switch 的 v1 形态）。入口读一次 `cpu_id()`，RQ 锁进出（`rq_lock_of`/`rq_unlock_of`）与切出/切入统计（`note_switch_prev`/`note_switch_next`）复用同一值；IRQ 屏蔽下 `tpidr_el1` 在调用期间不变，函数内不得重新读取。

### `for_each_sleeper(mut f: impl FnMut(&mut Task))`
> sched | 遍历全局 SLEEPQ 上所有睡眠者（head → tail）；契约：IRQ 屏蔽窗内。

### `pi_rq_lock() -> bool`
> sched | PI 重推 RQ 窗（4-3b PI 形 B——runnable 受捐盲区收口，42a794e0）：位感知取本核 runqueue 锁，返回 `phys` 配对 `pi_rq_unlock`（契约：SQ 锁已持 + IRQ 屏蔽窗内；KL 子窗须晚于本窗开启、早于本窗闭合——升序锁序唯一保证）。

### `pi_rq_unlock(phys: bool)`
> sched | 配对 `pi_rq_lock`（`phys=false` 退化窗不触——物理持有归外层，同 `sq_unlock` 的退化跳过语义）。

### `for_each_runnable(mut f: impl FnMut(&mut Task))`
> sched | 遍历本核 runqueue 环上全部 runnable 任务（head → 一圈）；契约：`pi_rq_lock` 窗内 + 回调不动 `rq_prev`/`rq_next`、不出入环不 block/wake（形 B 三趟重推并进本面；SMP 残留：只罩本核环）。

### `for_each_inflight_task(mut f: impl FnMut(&Task))`
> sched | 遍历**全体在役任务**（遥测进程账读口 op=4 刀，2310da74c）：SLEEPQ 头→尾 ＋ for cpu in 0..2 双 RQ 环走查三并集（freeze_by_pinned 三段同款形；遍历序确定性 SLEEPQ→RQ0→RQ1——截尾前缀语义的自述基础）。面 = Blocked+Ready+Running 全体在役（cur-in-ring 不变式）；Exited（REAPQ 瞬态）与 idle/park 语境结构性不在面。契约：SQ+RQ0+RQ1 三并集持锁窗内（0x84 op=4 SVC 入口 SQ_RQ_TABLE 预取形）＋ IRQ 屏蔽；回调只读（禁改链接字段、禁出/入队/入环、禁 block/wake）。`for_each_runnable` 的姊妹形——本核环 → 全体在役面。

### `rq_insert_kt(t: &mut Task)`
> sched | 把 `t` 链到本核 runqueue 环尾（ktest 手搭 runnable 专用；生产路径走 class enqueue/`enqueue_with_kick`——本函数不置 Ready、不路由；len/Σvruntime/DL_ON_RING 三账本经结构原语层入账）。

### `rq_unlink_kt(t: &mut Task)`
> sched | 把 `t` 摘出本核 runqueue 环（ktest 清理专用；不在环上幂等返回；账本出账同经结构原语层，与插入配对）。

### `density_reclass_kt(rq: &Runqueue, from: u8, to: u8)`
> sched | 机会五③密度账本化（2026-11-19）ktest 面：对给定（本地）Runqueue 做带档重登——[`Runqueue::density_reclass`] 的跨 crate 出口（pub(crate) 面 kernel/ktest 不可达；生产唯一调用者 = [`intent_settle_current_ext`] 锁包臂）。ktest 本地环单线程窗（timer/IRQ 未启）——RQ 锁契约的串行等价。与 TCB 档位写成对使用（settle 锁包的本地环镜像：只调其一即账本与走查漂移——DENS 族 D-3 钉的病理面）。

### `dens_on_ring_walk_kt(rq: &Runqueue) -> (usize, usize)`
> sched | 机会五③密度账本化（2026-11-19）ktest 面：对给定（本地）Runqueue 走查密度真值——[`Runqueue::dens_on_ring_walk`] 的跨 crate 出口（生产消费面 = `integrity_check` 金丝雀与 `Runqueue::resync_density` 重数）。

### `sleepq_check() -> usize`
> sched | SLEEPQ 链走查对账（自 [`integrity_check`] 的 SLEEPQ 段抽出——行为零变化；调度审计 S03 钉板的 ktest 直调口，v1.23）：从 head 沿 `sleep_next` 走到尾计步数，每访一个节点即执法 `crate::runqueue::RING_WALK_CAP`（成环/断链死循环在帽处 panic）。屏蔽窗内、窗内禁切换。

### `dl_on_ring_walk_kt(rq: &Runqueue) -> usize`
> sched | 机会五③密度账本化 ktest 面的 S5-c 姊妹口（v1.23 入册）：对给定（本地）Runqueue 走查在环 deadline 任务真值——`Runqueue::dl_on_ring_walk` 的跨 crate 出口（调度审计 S03 钉板：三处生产环走查同吃 `RING_WALK_CAP`，ktest 逐处走到）。

### `current_set_kt(t: *mut Task) -> *mut Task`
> sched | ktest 面（调度审计 S25 钉板，v1.23 入册）：把当前任务临时钉成 `t`（空指针 = 清空），返回换下的旧指针供成对恢复。ktest 在 `init` 前跑、CURRENT 恒空——`current_thread_key`/`current_deadline_state` 都以当前任务为源；回收排水刀的 `REAPLK-K` 用它把一枚手搭盒钉成当前任务。

### `refresh_effective(t: &mut Task)`
> sched | 重算 `t` 的有效优先级（4-3b 统一合成公式）。

### `sleepq_insertable(t: &Task) -> bool`
> sched | 入队前置判据（ktest RING3 直测用；生产执法 = `SleepQueue::insert_sorted`）。

### `sleepq_insert(t: &mut Task)`
> sched | 把 `t` 按 deadline 升序压入全局 SLEEPQ（ktest 手搭睡眠者专用）。

### `sleepq_unlink(t: &mut Task)`
> sched | 把 `t` 摘出全局 SLEEPQ（ktest 清理专用；不幂等）。

### `user_kills() -> u64`
> sched | 用户任务致死计数只读访问（G1.5 watchdog 断言用；A12 原子化）。

### `current_task_name() -> Option<&'static [u8]>`
> sched | cbox（黑匣子）读面：当前任务调试名。空态（boot 早期 CURRENT null/副核 park）= None——调用方落 `(boot)` 类占位名。读侧契约同 `current_task`（屏蔽窗/锁窗内读；cbox 钩子在异常入口 PSTATE.I=1 下调用，满足）。v1.11 随迁〔037ea2e1，经 c3717d95c 跨根收口入 base〕。

### `last_killed() -> &'static [u8]`
> sched | 最近被杀用户任务名只读访问（watchdog 断言「杀对了人」用）。

### `idle_loop() -> !`
> sched | idle 主循环（tickless）：runqueue 空且无睡眠者时屏蔽 CNTV + `wfi`。

### `throttle_yield_due(cur: *const Task) -> bool`
> sched | F5 限流垄断者强制让点判据（02634905，2026-11-16）：`cur` 持 `HELD_THROTTLE` 位即应让点（限流 cur 不再续跑、核回 idle/park）。消费点 = `sched.rs` 让点路径（`go.is_none()` 臂）。v1.11 随迁〔02634905，经 c3717d95c 跨根收口入 base〕。

### `on_irq_tick(_tf: &mut hal::trap::TrapFrame)` `unsafe extern "C"`
> sched | IRQ tick 槽（HAL `exception_irq` 经函数指针调）：expire 超时/片记账/pick 重调度。本体入口读一次 `cpu_id()`（IRQ 屏蔽下 `tpidr_el1` 在 handler 期间不变），reap 门、参与门、Draining 判定、LB tick 计数与副核让点分支复用同一值；handler 内不得重新读取。

### `on_sgi_resched(_tf: &mut hal::trap::TrapFrame)` `unsafe extern "C"`
> sched | SGI 重调度槽（副核经 eret 回 park 环承接；不进 tick 语义面）。

### `park_recheck()` `unsafe`
> sched | S-3a 副核 park 重查——自 `on_irq_tick` 的 cur==null 形态承接派发。

### `nearest_dl_throttle_wake() -> Option<u64>`
> sched | S5-c 逐任务限流的停泊醒源（深 park 醒源刀 2026-11-18）：`dl_on_ring()==0` 门常闭早退；门开 try_rq_lock（F3 非阻塞）只走本核环，过滤律镜像 lazy_unthrottle 四与门前三（**刻意不判到期**——过期 vd 必须入 min：停泊核要在已过期 vdeadline 醒），返被限流 DL 的 min vdeadline；try 失败返有界兜底臂 now+一片（锁竞争漏醒窗两形态〔对核偷取扫描持锁/SVC 窗放锁〕的严格更优收口——审查轮勘正）。阻塞 rq_lock 形违 F3 红线。

### 每核空闲预测与共享执行资源

`cpu_last_cstate(cpu)` 是最近一次空闲建议，不是固件下电回执。TEO 的命中与拦截桶均按次衰减；8 槽 Menu 短睡均值只计入实际早于预定时刻的非定时唤醒。按时完成的短定时事件推进历史环、淘汰旧样本，但不拉低下一次长睡眠的中断估计。

主核和副核使用相同的约束：非 Online 或已声明的 SMT 同胞仍有队列工作时只建议 C0；保留与排空中的同胞也参与检查。没有 SMT 描述时跳过同胞扫描。深睡偏置只调整回本判据，退出延迟仍受真实剩余时间和平台尾延迟帽双重限制。此判断不充当物理簇下电同步屏障。

### 定时到期的批次放置

到期和普通信号唤醒共用最终入队检查，但定时中断不逐任务跑全域能耗评分。仅对可迁移、已离开 CPU、非实时截止类的用户线程，在家核占空比超过 819/1024 且仍有工作时尝试分流。节能偏置、定时合并、UltraSaver 或距上次迁移不足 2 ms 时仍回家。首次需要时才建立一份候选表，按可投递集合减保留核、排除运行队列非空及物理同胞仍在工作的核；占空比至少 768/1024 的目标不参与。

可用余量为 `有效容量 × (1024 − 占空比) / 1024`，需覆盖线程当前有效需求。交互或 EPP Perf 取余量最大者，普通线程取够用的最小余量；并列优先同 LLC。最终在目标运行队列锁内再次验证生命周期，按实际入队核消耗同批物理核名额。没有满足条件的目标时不强制改变归属。仅是启发式分流，不是资源预留。

### `sched::sleep_alarm(cpu) -> Option<u64>`
> sched | 返回以硬件计数器周期为单位的有限睡眠闹钟，不是纳秒。CPU0 镜像全局队头，其它核只跟踪自己的最早有限截止。无期限等待、无闹钟或索引越界返回 `None`。同属一核的最早项被远端取消但仍有其他有限项时，允许一次早醒；在原截止持 SQ 重新投影。插入与删除在既有 SQ 窗内发布纯数值，锁外不读任务指针。`refresh_alarm_kt` 仅用于启动自测。

### `nearest_deadline_park() -> Option<u64>`
> sched | 停泊时合并 `sleep_alarm`、带限流翻期、逐任务 DL 截止、本核残留限流与排空重试。无任务且没有本地定时等待的副核可停表，靠入队 SGI 唤醒。忙核只收紧到本核闹钟与带翻期的较早者；不把过期 DL 任务截止写入忙核定时器。所有已因其它工作醒来的核仍可在 tick 帮助处理全局过期项。

### `nearest_deadline() -> Option<u64>`
> sched | 精确查询全局升序 SLEEPQ 队头与限流带截止的较早值。保持 `Some(u64::MAX)`（仅有无限等待）与 `None`（空队）之间的区别。该接口在 IRQ 屏蔽、满足 SQ 锁序时调用；不用于副核本地定时器投影。

### `yield_slice_return(&self, t: &mut Task, rq: &Runqueue)`（`Fair` 固有方法）
> class | yield 片归还（moss `yield_slice` 语义的 BerryOS 形态）——让出者不得带片优势。

### `pick_next_filtered(&self, rq: &Runqueue, _topo: &Topo, my_cur: *mut Task) -> Option<&mut Task>`（`Fair` 固有方法）
> class | 过滤版出选（S-2b inherent 方法——trait 冻结不动）；头部先 S5-c lazy unthrottle（04 号审计附记一：生产出选两口之一——与 `pick_next_if_above` 头部同源，deadline 限流解冻在两函数头部发生——dl_on_ring 门常闭时零扫描）；带内无 eligible 时取最小键。

### `pick_next_if_above(&self, rq: &Runqueue, _topo: &Topo, my_cur: *mut Task, v: i32) -> Option<&mut Task>`（`Fair` 固有方法）
> class | try_preempt 专用单圈门控出选（W3-Q93 双圈合一终形——2026-11-18 末笔合并 1e7872196 形胜替换 v1.13 所册 `pick_next_preempt` 形，语义等价：解冻→扫描→带门→出选，DL-B4 钉板）：`scan_with_eff` 单圈扫描三件套——头部 S5-c lazy unthrottle 与 `pick_next_filtered` 同源 → 单圈追踪最高带与带内最优 → 带门 `best_eff > v`（`ScanAcc::best_eff` 单源累加器；阈值 `v` 由调用方 `(*my_cur).prio_effective` 自读一次传入；契约 my_cur 非空）；门假（`best_eff <= v`）不出选、不消耗 head 槽位——miss 零副作用（advance/apply/note_pick 全在门后），幻影出选防线的单圈形态，替代退役的 `Runqueue::has_eff_above_filtered` 探峰前置；门真出选者 = `pick_next_filtered` 出选者（同扫描单源 + `advance_past` + `policy::apply` + `note_pick`）；解冻时序前移（探峰假也解冻）与 PURE_EEVDF 形退化（仅 v1 生产形消费）文档化接受见源注。

### `FairBand::new(band_id: u8, band: IntentBand) -> FairBand` `const`
> class | 显式带参数构造（M4 启动配置覆盖路径入口形状——数字进启动配置，不写死；band_id 域执法归调用方）。

### `FairBand::yield_slice_return(&self, t: &mut Task, rq: &Runqueue)`
> class | yield 片归还委托（trait 外 inherent 方法，`TaskClass` 分派臂消费；行为与 unit `Fair` 逐位一致，M4 入场券纪律）。

### `class_fair_intent(intent: u8) -> Option<FairBand>`
> class | **class_fair_intent 工厂**：按 intent 档建 `FairBand` 带实例——查 `berry_iprofile::band_of_intent`（首批现役集 0x02/0x03 → 该档带参数行；首批外档/保留域 → `None` = 无带，调用方回落现役单带 `Fair`，缺省行为零漂移）。集成面（06 号 §5「水通管道」任务①，2026-11-16 收口）：task→band 赋值已接——`class_of_task` 按 `intent_effective` 查本工厂，`sched.rs` per-task 原语六点消费（enqueue_with_kick/偷取重入环/tick/dequeue×2/yield）；intent 双落点 = `spawn_intent`（内核 spawn 面）与 EL0 attr 面（spawn 后落 intent，动态派生下一次原语调用即改带）；策略覆盖通道 `policy::band_of` 仍归 v3——本工厂只认 intent 档。

### `class_of_task(t: &Task) -> TaskClass`
> class | **class 赋值面单源**（M4 集成面收口）：task → class 实例——`intent_effective`（§11 带键）经 `class_fair_intent` 工厂查表：现役集 → `TaskClass::Band`（表行带参数），其余 → `TaskClass::Unit`（现役单带，缺省行为零漂移）。动态派生、零缓存：intent 结算借入改档或 EL0 attr spawn 后落档，下一次调度原语调用自然改带——「spawn 时 band 赋值」与「运行期 band 跟随」同一实现。消费面 = `sched.rs` per-task 调度原语六点；`pick_next_filtered` 是队列级扫描（混合带同环出选），不经 per-task 分派。
### `prime_tick_base(now: u64)`
> class | 把 tick 记账基准（`LAST_VCT` 或本核 `SmpCpu.last_vct` 槽）写成本刻读数——只写基准、不记账、不碰任务；给手驱样本打底，调用语境 = 屏蔽窗内的单线程手驱（ktest），运行期的基准只由 `TaskClass::tick` 写。（v1.22 补登：内核小刀第二批评审清偿 a8236287，2026-11-26 入轨——晚于 v1.21 升版窗，升版漏迁。）

### `set_uclamp_floor(v: u32)`（Wave 2CZ，CP-10）
> class | 写入**全局 UClamp 下限**（内核侧唯一写点；`v > 1024` 钳到 1024）。0 = 无全局提频（现行为零漂移）；1..=1024 = 全局下限——所有任务的 `effective_uclamp_min` 与它取 `max`，再受各自 `uclamp_max` 钳位（后台/维护档的上限钳位不被全局提频破坏）。

### `uclamp_floor() -> u32`（Wave 2CZ，CP-10）
> class | 读取全局 UClamp 下限（0 = 无提频）。写点 = 0x66 `power_uclamp_commit`（PM 服务自持 Process `RIGHT_MANAGE`）；读点 = `Task::effective_uclamp_min` 热路径。

### `TaskClass::yield_slice_return(&self, t: &mut Task, rq: &Runqueue)`
> class | yield 片归还的分派形（per-task 消费点——两臂同委托 unit `Fair`，行为零漂移）。

### `TaskClass::band(&self) -> Option<IntentBand>`
> class | 带参数投影（`Unit` = None）——ktest spawn 面断言与诊断面消费。

### `FairBand::quantum_cycles(&self) -> u64`
> class | 本带 quantum 的周期数（片授予〔`TaskClass::grant_cycles`〕与带配额〔`Self::consume` 懒武装〕的共用换算源）。v1.11 随迁〔e648147a，经 c3717d95c 跨根收口入 base〕。

### `FairBand::period_cycles(&self) -> u64`
> class | 本带 latency_target 的周期数（带预算期长——`Self::period_check` 判到期的参数源）。v1.11 随迁〔e648147a，经 c3717d95c 入 base〕。

### `FairBand::arm(&self, now: u64) -> bool`
> class | 带预算槽懒武装：未武装才 configure（quota = 本带 quantum、period = 本带 latency_target）。已武装槽不覆写——启动配置/ktest 显式 configure 优先（重配即清账翻期语义归 `band::configure` 单源）。v1.11 随迁〔e648147a〕。

### `FairBand::consume(&self, delta: u64, now: u64) -> bool`
> class | 带配额微记账（四 API·consume）：`delta` 周期数记入本带本期账——**quota = 本带 `quantum_ns`**（band 特有配额，替代 unit Fair 的全局 slice 锚）。**CBS 期内律**：只记本期内的周期数——`delta` 先剪辑到 `now − period_start`，跨期（旧期）部分不记入新期账（缺此律则翻期面粒度 > period 的带被误越线，ktest M4G 实测抓到 6 次假越线）。返 true = 本期**首**越线（调用方随后 [`Self::throttle_all`]——记账与环执法分两步，同 `band::consume` 契约；判定律/原子账单单源 `band::consume`，此处只携参 + 剪辑）。**Wave 2AS 起消费在 `BandAccount` 票锁内成对原子**——与翻期互斥，根治旧「CAS 后清账」窗里跨核消费被吞的丢账竞态。v1.11 随迁〔e648147a〕；**v1.14 签名扩 now 参**〔机会四②——now 自 FairBand::tick 入口单读线程化下发，剪辑界与 period_check 同参（「剪辑界 > period」理论窗消灭）；语义差=单边保守微差（恰边界翻期可迟一拍，亚 µs 级 vs 最小期 1ms，双兜底在席）〕。

### `FairBand::period_check(&self, now: u64) -> bool`
> class | 带翻期判（四 API·period_check）：到期判 = **本带 `latency_target_ns`**（band 特有延迟目标作预算期长）。返 true = 已翻期（调用方随后 [`Self::unthrottle_all`]）。**Wave 2AS 起翻期在 `BandAccount` 票锁内先清账、再 Release 发布新 deadline**——与消费互斥，读者见新期必见清零后的账；旧「deadline CAS 赢家后再清账」形态的丢账窗闭合。v1.11 随迁〔e648147a〕。

### `FairBand::throttle_all(&self, rq: &Runqueue) -> usize`
> class | 带级限流（四 API·throttle）：环扫置 HELD_THROTTLE + 带成员 VD 按 **`band.low_weight`** 重臂（被限流者垫后——带权重替代全局 prio_effective 的消费点）。deadline 任务豁免（`band_member`）。v1.11 随迁〔e648147a〕。

### `FairBand::unthrottle_all(&self, rq: &Runqueue) -> usize`
> class | 带级解限流（四 API·unthrottle）：环扫清 HELD_THROTTLE + 带成员 VD 按 **`band.high_weight`** 重臂（回场竞争给早截止——高权带回场不排尾）。v1.11 随迁〔e648147a〕。

### `TaskClass::grant_cycles(&self) -> u64`
> class | 授片量（per-task 分派——M4 并线第五刀）：`Unit` = 全局 `slice_cycles`（**零漂移**——现役所有非 band 任务不受影响）；`Band` = 武装槽 quota 镜像优先〔v1.14 机会四①——`quantum_cached` 经 `quota_cycles_of`，免每授片 cntfrq MRS+u128 软除法；未武装回落现算=本带 quantum_ns 的周期数，懒武装路径两值恒等；显式 configure 下授片跟随槽 quota〕（band 特有配额替代全局片——`sched.rs` 八 Band 可达授片点 + idle Unit 授片消费，interactive 短片/utility 长片的差异化源头）。v1.11 随迁〔e648147a〕。
### `TaskClass::grant_cycles(&self) -> u64`
> class | 授片量（per-task 分派——M4 并线第五刀）：`Unit` = 全局 `slice_cycles`（**零漂移**——现役所有非 band 任务不受影响）；`Band` = 武装槽 quota 镜像优先〔v1.14 机会四①——`quantum_cached` 经 `quota_cycles_of`，免每授片 cntfrq MRS+u128 软除法；未武装回落现算=本带 quantum_ns 的周期数，懒武装路径两值恒等；显式 configure 下授片跟随槽 quota〕（band 特有配额替代全局片——`sched.rs` 八 Band 可达授片点 + idle Unit 授片消费，interactive 短片/utility 长片的差异化源头）。v1.11 随迁〔e648147a〕。
### `TaskClass::grant_cycles_of(&self, t: &Task) -> u64`
> class | per-task 授片面（预算授片分派刀 2026-11-19）：`dl_grant`（sliceface 律——deadline ∧ preempt_threshold>0 → Some(budget)）命中返 budget，否则回落 [`Self::grant_cycles`] class 面。受预算执法任务集==受预算授片任务集（与 throttle_admissible 前两合取协调）；budget<=0 回落非断言（ktest 手造/生产 budget_ns=0 合法态——0 授片=语义僵尸，回落消解）。八授片点+idle 统一单习语消费。


**`SchedClass` trait 方法面**（class.rs，签名冻结——一字不改）：

| 方法 | 签名 | 语义 |
|------|------|------|
| `enqueue` | `fn enqueue(&self, t: &mut Task, rq: &mut Runqueue)` | 入环（EEVDF：vruntime 抬到均值的 Lag 补偿） |
| `dequeue` | `fn dequeue(&self, t: &mut Task, rq: &mut Runqueue)` | 出环 |
| `pick_next` | `fn pick_next(&self, rq: &Runqueue, topo: &Topo) -> Option<&mut Task>` | 出选（虚拟截止期最小者；`&Runqueue` 下经裸指针返回 `&mut Task`） |
| `tick` | `fn tick(&self, t: &mut Task, rq: &mut Runqueue)` | 片记账（CNTVCT 周期递减；耗尽置重调度） |
| `priority` | `fn priority(&self) -> i32` | 类优先级（EDF = `PRIO_DEADLINE`） |

---

## 二、策略服务（policy.rs）

0x83 `berry_policy_bind` 六 op 的写侧底座：active/shadow 双轨道 + gen 换表 + divergence 对账。

### `bind(tbl: &'static [Entry])`
> policy | 绑定表（v1 仅内核侧 ktest/boot 期调用；v3 由 `policy_bind` 经共享环换表）。

### `bind_gen(tbl: &[Entry], gen: u64) -> bool`
> policy | 带世代的换表 + 陈旧拒收（v3 `policy_bind` 换表协议的写侧底座）。

### `bind_gen_shadow(tbl: &[Entry], gen: u64) -> bool`
> policy | 绑 shadow 表（COMMIT + SHADOW flag 语义——双轨道写侧）：校验 + 发布。

### `gen() -> u64`
> policy | 当前活跃快照的世代数（读点观察用）：未绑 → 0。

### `shadow_gen() -> u64`
> policy | shadow 侧 gen 观察（双轨道遥测/对账）：从未绑定 → 0。

### `unbind()`
> policy | 解绑：翻转 `ACTIVE` 回 `SENTINEL_EMPTY` 哨兵（读路径回落）。

### `bind_stashed(tbl: &'static [Entry])`
> policy | 留底在位的表并绑新表（v1.25——2026-12-06 berry-power 策略表刀）：同一把写者锁窗内先抄走活跃快照、再按 `bind` 的语义发新表——给「绑—用—解」的临时写者（boot 演示）用，被它顶掉的别人的表留得住。

### `restore_stash_if_gen(gen: u64) -> Option<bool>`
> policy | 按世代还原留底（v1.25）：活跃快照的 gen 等于 `gen`（且已绑）才动——留底时有表在位就把留底以新世代发布回去，留底时未绑就翻回 `SENTINEL_EMPTY`，回 `Some(留底时是否有表)`；活跃的不是这一代则不动、留底作废，回 `None`；没留过底就按「解自己的表」处理，回 `Some(false)`。

### `unbind_if_gen(gen: u64) -> bool`
> policy | 按世代解绑（v1.24 补登——fe3351c4a ai_probe 刀 2026-12-04 入轨，升版漏迁）：活跃快照的 gen 等于 `gen`（且已绑）才翻回 `SENTINEL_EMPTY`，回 true；活跃的不是这一代或本来就未绑 → 不动，回 false。

### `bound() -> bool`
> policy | 接口是否在位（测试观察用）：已发布快照（含空表）→ true。

### `apply(task: &mut Task)`
> policy | 决策路径挂钩：pick_next 出选后调用；查到指令 → 写 TCB 表示法字段。

### `placement_hint(task_key: u64) -> u8`
> policy | 该 key 当前绑定的放置偏置（动作空间①：`调点调度-v1.3` §6 placement）。

### `band_of(task_key: u64) -> u8`
> policy | band 选择位读出口（v1 纯预留：写路 `snap_insert` 恒 `BAND_SEL_NONE`，与接口缺席等价；v3 `policy_bind` 开 band 位真值写入后即 task→band 赋值的策略覆盖通道，消费面 `class.rs::class_fair_intent` 同批。ADR #21 带内纪律：band/intent 不入 AI 动作空间）。读纪律同 `placement_hint`。

### `promote() -> Result<bool, PublishFull>`
> policy | shadow → enforced 原子转正（PROMOTE）：读当前 shadow 活槽 → 一次 ~4KiB 受控拷贝 → `publish` 单条 Release store 原子转正。`Ok(true)` 转正、`Ok(false)` shadow 从未绑定、`Err(PublishFull)` 三槽满覆盖未转正（v1.23 改返 `Result`——调度审计 S22 止血：`publish` 入口先走读者协议刷本核读标记，阻塞集恒不超过两槽，两核三槽下 `Err` 不可达；syscall `policy_bind` op3 把它折成可重试的 -EAGAIN）。

### `hazard_set_kt(cpu: usize, slot: u32)`
> policy | ktest 面（v1.23 入册）：把 `cpu` 核的 ACTIVE 侧在读标记（`HAZARD`）置成 `slot`——模拟该核「最近一次读窗停在该槽且此后不再 pick」的停泊形态。生产路径该位只由读者协议 `active_snap` 写。

### `hazard_get_kt(cpu: usize) -> u32`
> policy | ktest 面（v1.23 入册）：读 `cpu` 核 ACTIVE 侧在读标记原值（钉板存盘/恢复用；`SLOT_NONE` = 该核未在读）。

### `active_slot_kt() -> u32`
> policy | ktest 面（v1.23 入册）：当前活跃槽号（`ACTIVE` 一次 Acquire 载入——`SENTINEL_EMPTY` = 未绑）。纯观察、不发 hazard：要在 ktest 里「读一次 `active_snap`」用 [`gen`](#gen-u64)。

### `demote()`
> policy | enforced → shadow 降级（DEMOTE）：单条 Release store 把 `ACTIVE` 打回 shadow 槽。

### `reject_stats() -> RejectStats`
> policy | 读拒收入账四计数（Relaxed 快照——纯统计，无重置面）。

### `divergence_count() -> u64`
> policy | 对账期内决策不一致次数（shadow 会做的 ≠ active 做了的：weight 或 EPP）。

### `shadow_eval_count() -> u64`
> policy | 对账期内 shadow 决策评估次数（divergence 率的分母）。

### `divergence_reset()`
> policy | 清零对账计数（两个计数器同清——新对账期从零起算）。

---

## 三、层级预算（band.rs）

intent 带级 CPU 包络（quota/period）：限流只叠不加、翻期事件驱动。

### `configure(band: u8, quota: u64, period: u64, now: u64) -> bool`
> band | 配置某带包络（启动配置面——§7「数字进启动配置」；quota/period 均正才受理）。

### `band_on(band: u8) -> bool`
> band | 该带包络是否在执法（quota/period 均正且带在表内）。

### `quota_cycles_of(band: u8) -> Option<u64>`
> band | 武装槽 quota 镜像读（04 号审计机会四①，2026-11-17）：已武装（quota∧period 均正——`armed` 单源判）→ Some(quota)=configure 写入的冷配置镜像；未武装/越界 → None（调用方回落现算）。读法=band_on 同款（屏蔽窗契约）；不进 lib.rs re-export——消费面在 class.rs quantum_cached 私有形（grant/rearm 三点）。显式 configure≠表行时授片跟随槽 quota（有意语义——与 arm「显式 configure 优先」同向，M4 启动配置覆盖路径须记名）。

### `state(band: u8) -> Option<BandBudget>`
> band | 槽快照拷出（ktest / telemetry 观测面；越界 → None）。

### `consume(band: u8, cycles: u64) -> bool`
> band | 微记账：把 `cycles` 周期数记到 `band` 本期账上（包络关/带越界 → false）。**Wave 2AS 起在 `BandAccount` 票锁内成对原子**——与翻期互斥，根治旧「CAS 后清账」窗里跨核消费被吞的丢账竞态。

### `period_check(band: u8, now: u64) -> bool`
> band | 事件驱动周期翻转：`now ≥ deadline` 即翻期（tick / pick_next 顺带调）。**Wave 2AS 起在 `BandAccount` 票锁内先清账、再 Release 发布新 deadline**——与消费互斥，读者见新期必见清零后的账；旧「deadline CAS 赢家后再清账」形态的丢账窗闭合。

### `throttle_all(band: u8, rq: &Runqueue) -> usize`
> band | 带级限流：扫环上带成员（intent_effective == band 的 fair 任务）置 `HELD_THROTTLE`。

### `unthrottle_all(band: u8, rq: &Runqueue) -> usize`
> band | 带级解限流：扫环上带成员清 `HELD_THROTTLE`（只清本位——FROZEN 不动）。

### `any_armed() -> bool`
> band | 是否存在任一武装槽（pick 扫描的 lazy 执法门——零武装时逐节点零成本；Relaxed 纯统计门，同 `DEADLINES` 口径）。v1.11 随迁〔5131ebcd，经 c3717d95c 跨根收口入 base〕。

### `total_util_q12() -> u64`
> band | **CP-14 admission band 项读出口**（Q12 定点——1.0 = 4096；未武装恒 0）：全武装带 `Σ quota×4096/period`（向下取整、饱和累加；冷配置镜像——configure 唯一写点，读者 Acquire 载入）。与 `DL_TOTAL_UTIL_Q12` 相加后与 `DL_UTIL_MAX_Q12`（3891 = 0.95）比较——band 预算显式计入 deadline admission 头寸（M5 补写件）。

### `nearest_throttle_wake() -> Option<u64>`
> band | 最近限流带截止（SMP-01 F5 强制让点的醒源面，2026-11-16）：`armed` 且 `throttled` 镜像真的槽中 `DEADLINES` 最小值——即最早「翻期解限」时刻。无（未武装/无一在限流）→ None。消费点 = `sched.rs::nearest_deadline`/`nearest_deadline_park`（与 SLEEPQ 队头 min 合并；醒源刀起 park 形另并逐任务第三源）：F5 强制让点后停泊核在带翻期时刻自醒（tick → `band_period_sweep` 翻期解限 → pick 回场）——缺此面则深 park（mask CNTV 无 tick）把「让点」变「永久饿死」。读序：`throttled` 镜像先行、`deadline` Acquire 后随（与翻期「清镜像 + Release 发布新 deadline」配对——Wave 2AS 起发布面在 `BandAccount` 票锁内成对原子）。v1.11 随迁〔02634905，经 c3717d95c 入 base〕。

### `lazy_enforce(t: *mut Task)`
> band | 单成员 lazy 执法（pick 扫描逐节点调；调用契约 = 本核 RQ 锁/屏蔽窗内、`t` 为本环在环任务）。未武装槽/deadline 豁免（`band_member` 单源）→ 零动作。双窗门 `any_armed` 在扫描外层。v1.11 随迁〔5131ebcd〕——SMP-01 F1 修（CAS 输家核残留限流位深 park 无 tick 结构性饿死）。

---

## 四、EAS 能效（em.rs + util.rs + sched.rs EAS 放置面）

EM 频点表（形状不落算法）+ per-CPU util EWMA + overutilized 回退判据 + EAS 放置决策/现役面（v1.10 起含 `eas_pick_place`/`eas_place`——06 号 §5 水通管道②首接，2026-11-16）。

### `em_register(domain: usize, cpu_mask: u32, points: &[EmPoint]) -> bool`
> em | 注册/重注册某域 EM 表（boot/ktest 期单写者；真机 DT 解析后调用）。

### `em_valid(domain: usize) -> bool`
> em | 域是否已注册有效 EM 表（Acquire 载入——true 保证表内容已同步可见）。

### `em_domain(domain: usize) -> Option<EmDomain>`
> em | 拷出某域 EM 表快照（ktest/消费者观测面；未注册/越界 → None）。

### `em_is_symmetric_online(nr_cpus: usize) -> bool`
> em | 只针对在线 CPU 集合 `0..nr_cpus` 判断已注册性能域是否对称（32 核全域 = `0xFFFF_FFFF`，更少核按位截取；Wave 2CF 起 32 核不再漏 CPU31）。

### `em_max_capacity(domain: usize) -> u32`
> em | 最高频点容量（overutilized 阈值/选核的容量基准；未注册/越界 → 0）。

### `em_max_capacity_of_cpu(cpu: usize) -> u32`
> em | 本核所属域的最高频点容量（CP-09 EAS M2 域修，dcf359c5）：多域（大小核）拓扑下各域容量各异，「本核相对本域容量」才是 overutil 语义——修域 0 硬编码（此前 `em_max_capacity(0)`，单域 QEMU 零漂移、多域语义错）。域归属扫描与 `eas_pick_cpu`/`eas_pick_place` 候选域成员判同口径（首含位域）；cap 0 语义归 `overutil_judgment` 钳 1（无据保守回退）。消费点 = `util::overutilized`。

### `em_min_power(domain: usize) -> u32`
> em | 最低频点功耗（域最低能耗/空闲基准——首点即最低频点；未注册/越界 → 0）。

### `em_register_qemu_virt() -> bool`
> em | QEMU virt 默认表：单域 CPU0-31、三点 250M/500M/1G（TCG 对称核建模；Wave 2CF 起全域 32 位位图——离线核由 `online_cpu_mask` / `nr_online_cpus` 裁剪）。

### `util_window_vct() -> u64`
> util | 窗长（VCT cycles）= `CNTFRQ / UTIL_WINDOW_HZ`。

### `util_accumulate(cpu: usize, delta_cycles: u64)`
> util | tick 面调用：累计本核运行时间（每 tick 的 CNTVCT delta cycles）。

### `util_tick_window(cpu: usize, now: u64)`
> util | 窗口到期检查（tick 内调用）：到期则折叠一窗 EWMA。

### `cpu_util(cpu: usize) -> u32`
> util | PM 消费面：读当前 EWMA（0..=1024——与 `Topo::capacity`/EM capacity 同标）。

### `overutilized(cpu: usize) -> bool`
> util | 指定核是否 overutilized（EAS 回退判据）。

### `any_overutilized() -> bool`
> util | 全域 overutilized（任一核超 → true——Linux EAS 全域回退口径）。

### `util_reset(cpu: usize)`
> util | 清零重开窗（ktest/boot 期清场专用——生产路径无重置消费面）。

### `util_idle_fold(cpu: usize)`
> util | park 入口折一窗（SMP-01 修正：parked 核 util 冻结喂跨核读者，5131ebcd）。缺口：深 park（mask CNTV）后本核无 tick = `util_tick_window` 的折叠永不发生——EWMA 冻结致 `any_overutilized`（EAS 全域回退门）恒判 overutil、对核 `eas_place` utils 快照失真，EAS 选核整域死亡。修法 = park 入口无条件折一窗（accum 取走真值、elapsed = 距上次翻窗实差；数学面与 `util_tick_window` Fold 分支同源〔`ewma_fold` 单源〕，仅去「窗口到期」门）。调用契约：本核 IRQ 屏蔽窗内、只触本核槽。v1.11 随迁〔5131ebcd，经 c3717d95c 跨根收口入 base〕。

### `eas_pick_place(domains: &[EmDomain], utils: &[u32], hint: u8, task_util: u32) -> Option<usize>`
> sched | EAS 放置决策（**纯决策面**——输入全注入，ktest 钉板对象）：placement hint → `berry_em` `eas_pick_cpu` 的组合律。判序：①hint 词汇执法（0 无意见/越域值 → None 不进 EAS 面；{1=偏 little, 2=偏 big} 在此消费面收口）；②overutil 系统级门控（任一候选域任一成员核 util 超域顶容量 80% → None，判定律单源 `berry_emface::overutil_judgment`）；③hint → prev_cpu 映射（1→CPU0/2→CPU1）享平局保护（「只在严格更省时迁移」= 偏好非钉死）；④`eas_pick_cpu` 两段选核（EM 无据/放不下 → None 同回退）。

### `eas_place(task_key: u64) -> Option<usize>`
> sched | EAS 放置（**现役面收集** + 决策——`place` 的 SMP 消费面，ktest 直调面；par 门在 `place` 不在此）。三源真值：EM 域表（`em_domain`——boot `em_register_qemu_virt` 注册）+ per-CPU util EWMA（`cpu_util`——PM 频率信号同源读面）+ policy placement hint（overutil 门控在彼，本面快照再判）。hint 无意见/overutil/EM 无据/放不下 → None（`place` 回退现役 K=2 启发式）。**Wave 2BW/2CC**：utils 快照从硬编码 2 核升 `UTIL_NR_CPU=32` 全域槽——切片长 = `nr_online_cpus()`，4/6/8/16/32 核拓扑不再只看 CPU0/1。

---

## 五、测量（hdr.rs + `berry_hdrface` re-export）

HDR 直方图（897 桶对数尺）+ per-CPU 切换/唤醒延迟双路 + 跨核合并分位。W3-Q16（cf9e253）起形状常量/桶映射律/分位秩/`Hdr`·`CpuHdr` 原子直方图单源外迁 `berry-hdrface`（host 可测钉板），hdr.rs 留 8 条裸并发机械（per-CPU 存储/槽化/写入口/合并读面），其余 12 项 `pub use` re-export——`berry_sched::` 调用路径不变（re-export 族条目语义描述仍以 `berry_hdrface` 源 doc 为准）。

### `bucket_of(value: u64) -> usize`（re-export）
> hdr | 值 → 桶下标（纯函数；`record` 的 O(1) 映射独立成函数供 ktest 全域钉板）。判定律单源 `berry_hdrface::bucket_of`（W3-Q16 外迁族，`intent_valid` 同款）。

### `bucket_upper(idx: usize) -> u64` `const`（re-export）
> hdr | 桶下标 → 桶上界（含）。分位返回值 = 命中桶的保守上界。单源 `berry_hdrface::bucket_upper`。

### `Hdr::new() -> Self` `const`（re-export）
> hdr | const 构造（无 doc；零桶 + 哨兵 min/max + count 0）。单源 `berry_hdrface::Hdr`。

### `Hdr::record(&self, value: u64)`（re-export）
> hdr | 记录一个值（热路径：一次 clz + 一次移位 + 四次本核原子 RMW——零分配零 panic）。

### `Hdr::percentile(&self, pm: u64) -> u64`（re-export）
> hdr | 分位查询（千分比入参：p50 → 500、p99 → 990、p99.9 → 999；零样本 → 0）。

### `Hdr::percentile_rank(&self, rank: u64) -> u64`（re-export）
> hdr | 第 `rank` 小样本所在桶的保守上界（rank ∈ 1..=N，越界帽到界内；零样本 → 0）。

### `Hdr::total(&self) -> u64`（re-export）
> hdr | 总样本数（读者 N 的 Acquire 读最先——模块头读序纪律）。

### `Hdr::min_value(&self) -> u64`（re-export）
> hdr | 精确最小值（u64::MAX ⇔ 零样本——打印端 n>0 门控后必真值）。

### `Hdr::max_value(&self) -> u64`（re-export）
> hdr | 精确最大值（0 ⇔ 零样本；原值口径——超 `HDR_MAX_VALUE` = 钳位失真信号）。

### `Hdr::bucket(&self, idx: usize) -> u64`（re-export）
> hdr | 单桶计数读（dump/导出面原料；越界 → 0）。

### `Hdr::reset(&self)`（re-export）
> hdr | 清零回出生态（ktest 清场/基准多轮跑专用——单写者语境调用）。

### `CpuHdr::new() -> Self` `const`（re-export）
> hdr | const 构造（无 doc；静态预储 .bss——boot 后永不增长）。单源 `berry_hdrface::CpuHdr`。

### `record_switch_lat(v: u64)`
> hdr | 热路径写：记一笔本核切换延迟（cpu_id 内读 + 拓扑槽外防御收敛尾槽）。

### `record_wake_lat(v: u64)`
> hdr | 热路径写：记一笔本核唤醒延迟。

### `cpu_hdr(cpu: usize) -> Option<&'static CpuHdr>`
> hdr | 取 `cpu` 槽只读引用（越界 None）；生产热路径写走 record_* 两写面。

### `cpu_reset(cpu: usize)`
> hdr | 清 `cpu` 槽双路（ktest 清场；单写者语境——`Hdr::reset` 同政策）。

### `merged_percentile(k: LatKind, pm: u64) -> u64`
> hdr | 合并分位（千分比入参，语义同 `Hdr::percentile`；各核 N 先 Acquire 读、桶后读）。

### `merged_total(k: LatKind) -> u64`
> hdr | 合并总样本数（Σ各核 N）。

### `merged_min(k: LatKind) -> u64`
> hdr | 合并最小值（跳过空核的 u64::MAX 哨兵；全空 → u64::MAX）。

### `merged_max(k: LatKind) -> u64`
> hdr | 合并最大值（原值口径；全空 → 0）。

---

## 六、任务（task.rs）

`Task` TCB + 构造器族 + 持有集位图常量。

### `Task::new_kernel(entry: extern "C" fn(usize) -> !, arg: usize, name: &'static [u8]) -> Box<Task>`
> task | 分配一个新内核线程：16KiB 栈 + 由 `new_kernel` 接线的初始上下文。

### `Task::new_kernel_with_as(entry: extern "C" fn(usize) -> !, arg: usize, name: &'static [u8], ttbr0: usize, asid: u16) -> Box<Task>`
> task | 同 `Task::new_kernel`，但挂地址空间（2b-2：`ttbr0`/`asid`，0/0 = 无 AS）。

### `Task::try_new_kernel_with_as(entry: extern "C" fn(usize) -> !, arg: usize, name: &'static [u8], ttbr0: usize, asid: u16) -> Option<Box<Task>>`
> task | `Task::new_kernel_with_as` 的 try 版（3b3 H2）：栈/TCB 任一分配失败返 None。

### `Task::new_user_with_as(entry_va: usize, arg: usize, arg1: usize, tls: [usize; 4], sp0_va: usize, name: &'static [u8], ttbr0: usize, asid: u16, proc_tag: usize) -> Box<Task>`
> task | 用户线程版（2b-4 首个 EL0）：`entry_va`/`sp0_va` 为用户 VA（须已映射）（v1.21：签名扩 `tls: [usize; 4]` 第四参——TLS 寄存器协议刀 ca8e1a1b8，同 `try_prepare_user` 本批，递入 `try_new_user_with_as`）。

### `Task::try_new_user_with_as(entry_va: usize, arg: usize, arg1: usize, tls: [usize; 4], sp0_va: usize, name: &'static [u8], ttbr0: usize, asid: u16, proc_tag: usize) -> Option<Box<Task>>`
> task | `Task::new_user_with_as` 的 try 版（3b3 H2）：16KiB 栈 + TCB 装箱任一 OOM 返 None（v1.21：签名扩 `tls: [usize; 4]` 第四参——经 `TaskContext::new_user` 落任务上下文 r[4..7]，ca8e1a1b8）。

**`Task` 公有字段速览**（详注 → `sched/src/task.rs` L103 起）：

| 字段 | 类型 | 一句话 |
|------|------|--------|
| `ctx` / `kstack` / `name` / `state` | `TaskContext` / `Option<Box<[u8]>>` / `&'static [u8]` / `TaskState` | 切换上下文 / 私有内核栈 / 调试名 / 任务态 |
| `slice_left` | `u64` | 剩余时间片（周期数口径，DVFS 不漂移） |
| `vruntime` / `vdeadline` | `u64` / `u64` | EEVDF 虚拟运行时间 / 虚拟截止期（`Fair` 消费） |
| `ttbr0` / `asid` | `usize` / `u16` | 地址空间（0/0 = 无 AS） |
| `proc_tag` / `pinned` / `thread_key` | `usize` × 3 | 进程标签 / Process ObjRef 钉住 / Thread ObjRef 钉住（语义归 `内核`） |
| `home_cpu` / `spread` / `placement_hint` | `u8` / `bool` / `u8` | 归属核 / 可铺核资格位 / 放置偏置（EAS-1 首刀） |
| `held_locks` | `u8` | 持有集位图（切换舞蹈按位集逆序放/正序重取） |
| `svc_mask` / `preempt_threshold` | `u8` / `i32` | SVC 持锁类位集 / 抢占阈值 |
| `prio_base` / `prio_effective` / `pi_inherited` | `i32` × 3 | 基础 / 有效 / PI 捐赠优先级 |
| `duration_hint_ns` / `epp` | `u64` / `EppHint` | 时长提示 / EPP 偏好 |
| `intent_declared` / `intent_effective` / `intent_hop` / `intent_since` / `intent_acc` | `u8`/`u8`/`u8`/`u64`/`u64` | intent 声明档 / 生效档 / 跳数 / 时戳 / 记账 |
| `wait_obj` / `wait_signals` / `wait_deadline` / `wait_since` | `usize`/`u64`/`u64`/`u64` | SLEEPQ 等待四元组 |
| `wakeup` / `wake_vct` | `Cell<WakeReason>` / `Cell<u64>` | 唤醒原因 / 唤醒时刻戳（interior mutability） |

**常量**：

| 常量 | 值 | 语义 |
|------|-----|------|
| `STACK_SIZE` | `16 * 1024` | 内核栈 16KiB |
| `HELD_SQ` / `HELD_RQ0` / `HELD_RQ1` / `HELD_REAPQ` / `HELD_TABLE` | `1<<1` / `1<<2` / `1<<3` / `1<<4` / `1<<5` | 结构锁五位（SQ/双 RQ/REAPQ/表锁） |
| `HELD_FROZEN` | `1<<6` | freeze 冻结位（W3-Q12 起位值单源 `berry_ringface::HELD_FROZEN`，task.rs re-export 维持 `berry_sched::` 引用路径零改动） |
| `HELD_THROTTLE` | `1<<7` | band 限流位（W3-Q12 起位值单源 `berry_ringface::HELD_THROTTLE`，同上 re-export 面） |
| `PRIO_DEADLINE`（class.rs） | `1000` | deadline 类优先级（EDF 准入门） |

---

## 七、环形队列（runqueue.rs）

侵入式双向环（`NonNull<Task>` 裸指针 + `Cell` interior mutability）+ `Topo` 拓扑。

### `linkable(t: &Task) -> bool`
> runqueue | 入环前置判据：`t` 的链接字段须均 `None`（不在任何环上）。

### `Runqueue::new() -> Self` `const`
> runqueue | const 构造（无 doc；空环哨兵——head 指自身）。

### `Runqueue::len(&self) -> usize`
> runqueue | 环长（走查对账用；Relaxed 免锁读——c-2b slice 3 原子化）。

### `Runqueue::int_count(&self) -> usize`
> runqueue | 机会五③密度账本读：interactive(0x02) 在环数（消费面 = 偷取快照两 load 之一）。Relaxed 免锁读同 [`Self::len`] 口径：跨核读者不撕裂，本核锁窗内读者值稳定。

### `Runqueue::util_count(&self) -> usize`
> runqueue | 机会五③密度账本读：utility(0x03) 在环数。口径同 [`Self::int_count`]（命名消歧见字段注——与 utilization EWMA 族无涉）。

### `Runqueue::resync_density(&self) -> (usize, usize)`
> runqueue | 机会五③（2026-11-19）全环重数两带在环数并回写账本（洗账面——仅测试/诊断用，照 [`Self::resync_vruntime_sum`] 纪律；生产路径 intent 变更全经 link/unlink/`density_reclass` 入账；调用契约同 [`Self::ring_check`]——环变更屏蔽窗内或其串行等价）。

### `Runqueue::resync_vruntime_sum(&self) -> u64`
> runqueue | 全环重算 Σvruntime 并回写账本（S2b+ 洗账面——仅测试/诊断用）。

### `Runqueue::ring_check(&self) -> usize`
> runqueue | 环完整性走查（复盘雷 2 残留诊断）：head 沿 `rq_next` 走一圈须回 head。

### `Runqueue::is_empty(&self) -> bool`
> runqueue | 队列是否为空。

### `Topo::single() -> Self` `const`
> runqueue | 单核拓扑（G0/G1）。Wave 2CS 起 `Topo` 增两字段：`llc_mask: [u32; PERCPU_SLOTS]`（每核同 LLC 域位图——v1 源 = EM 域 `cpu_mask` ∩ 在线掩码，真机 DT/CLIDR 后换真源）与 `reserved_mask: u32`（管家核位图——v1 恒 0，bootparams `reserved_cpu` 键归后续刀）。

### `Topo::set_reserved_cpu(&mut self, cpu: u32)`（Wave 2CW，CP-19）
> runqueue | 把 `cpu` 标为管家核（`reserved_mask` 置位；域外静默零动作——bootparams 域执法在 bpface）。

### `Topo::clear_reserved(&mut self)`（Wave 2CW，CP-19）
> runqueue | 清空保留核位图（ktest 收口 / 缺省态）。

### `Topo::reserved_mask(&self) -> u32`（Wave 2CW，CP-19）
> runqueue | 保留核位图读出口（`bit i` = CPU i 保留给 housekeeping / advisor）。

**未导出面**（`pub(crate)`，调度核内部执法——外部勿调）：

- `Runqueue::link_back(&self, task: NonNull<Task>)` — 尾插入环（unsafe；`enqueue` 的底座）
- `Runqueue::unlink(&self, task: NonNull<Task>)` — 摘出环（unsafe；`dequeue` 的底座）

---

## 八、intent（intent.rs）

intent（u8）第一类输入：六档词汇表（ADR #58）+ send/recv 两侧结算 + 新任务缺省档产品级覆盖（G5 boot-params）。

### `intent_valid(v: u8) -> bool`
> intent | intent 值合法域（0x00–0x05；入口治理随声明入口 syscall 落地，判别先冻结）。W3-Q13 起判定律单源 `berry_intface::intent_valid`，intent.rs 转为 `pub use` re-export（`berry_sched::intent_valid` 调用路径不变）——本地 pub fn 计数 3→2。

### `set_intent_default(code: u8)`
> intent | 设置新任务缺省 intent（boot 早期、首个 spawn 前；编码域执法归调用方——词表映射在 bootparams::parse）。G5（§1.6-补，345739e1）`intent_default` boot-param 消费注入面。

### `intent_default() -> u8`
> intent | 读新任务缺省 intent（`Task` 装配点消费——task.rs `try_assemble`）；缺省 `INTENT_UNSPECIFIED` = 现役行为零漂移（产品显式声明才发生变更）。

### `set_timer_slack_ns(ns: u64)`
> intent | 设置系统缺省 timer slack 纳秒值（boot 早期；值域 [0, 999_999_999] 执法归 bootparams 词表——本面信任调用方）。CP-11（§3.8 机制面·2026-11-15，988944e09）——boot-params 第三键 `timer_slack` 的内核全局存（slackface `PolicyTriple.timer_slack_ns`）。缺省 0 = 无松弛 = 现役行为零漂移（空 params 镜像逐位不变——`INTENT_DEFAULT` 同款合同）；原子 Relaxed：boot 单写者 + 之后 `block_current` 多核只读。

### `timer_slack_ns() -> u64`
> intent | 读系统缺省 timer slack（`block_current` 消费点）。

### `timer_slack_defer(intent: u8, deadline_vct: u64, slack_ns: u64, freq: u64) -> u64`
> intent | timer slack 的 LATE-only 顺延判定律消费面（纯函数；判定律单源 `user/berry-slackface`——L1 late-only / L2 最紧不越两律）。语义：`intent` 档 **>= UTILITY**（UTILITY/BACKGROUND/MAINTENANCE 三档）才顺延；**交互零牺牲**（INTERACTIVE/LATENCY_CRITICAL 不加）+ 未声明零漂移（UNSPECIFIED 不加）；保留域（0x06..）保守回 exact。数学面：零 slack / 异常频率 / 无限等哨兵（`u64::MAX`）恒等；否则 ns→tick **截尾**换算（实际顺延恒 ≤ 声明 slack，LATE-only 永不提前），顶域夹 `u64::MAX - 1`（不回绕、不撞无限等哨兵）。

### `timer_slack_ns_for_intent(intent: u8) -> u64`
> intent | 读指定 intent 档位的**表值 timer slack**（纳秒；单源 = `berry_iprofile::lookup_watch` 的 `timer_slack_ns` 列——手表表六档行）。词表外（`0x06..`）返全局缺省 [`timer_slack_ns`]（保守回 `global`，不借表值优势）；`INTENT_UNSPECIFIED` 也走表值（50ms）。本函数只做表值读取；与全局帽的合成（`min`）在 [`timer_slack_defer_for_intent`] 内完成。

### `timer_slack_defer_for_intent(intent: u8, deadline_vct: u64, global_slack_ns: u64, freq: u64) -> u64`
> intent | **per-intent 分级 timer slack**（Wave 2BT——`block_current` 消费面）：全局帽 `timer_slack_ns`（bootparams 第三键 `timer_slack`）**帽住**表值 [`timer_slack_ns_for_intent`]，LATE-only 顺延取 `min(全局帽, 表值)`。全局帽 0（缺省）恒等零漂移；全局帽 > 0 时六档各自聚合到自身表值与全局帽的较小者（LC=0、IA=10ms、UNSPEC=UTIL=50ms、BG=500ms、MAINT=10s——帽收紧只可能更省电，永不放大表值）；词表外（`0x06..`）直接用全局帽（保守回 exact 的对偶：不借表值）。与 [`timer_slack_defer`] 的差异：本函数**不做 intent 档门控**（LC 的 0 表值即 exact），且 `slack_ns` 参语义从「直接顺延量」换为「全局帽」。

### `timer_slack_defer_for_intent_coalesce(intent: u8, deadline_vct: u64, global_slack_ns: u64, freq: u64) -> u64`
> intent | **per-intent 分级 timer slack + 网格聚合**（Wave 2CI——`block_current` 的聚合编排消费面，[`crate::tier::timer_coalesce_enabled`] 门开时走本函数）：与 [`timer_slack_defer_for_intent`] 同做「全局帽帽住 IntentProfile 表值」的合成，但把合成后的 slack 交给 [`timer_slack_coalesce`] 做**网格对齐聚合**（同一网格桶内的零散定时器精确收敛到同一硬件唤醒时刻），而不是 `+delta` 精确顺延。语义保证不变：LATE-only（结果 ≥ deadline）、不越合成 slack、不回绕、不撞 `u64::MAX` 无限等哨兵。

### `profile_table_snapshot() -> [IntentProfile; 6]`
> intent | 拷一份当前运行时 IntentProfile 表（Wave 2CG——`TypedSpinLock` 保护，读窗 O(1)）。缺省逐位等价 `berry_iprofile::WATCH_PROFILE_TABLE`（零漂移）；换装后等价新表。

### `profile_table_install(candidate: &[IntentProfile]) -> bool`
> intent | 运行时换装 IntentProfile 表（CP-11 §3.8「表运行时更新 + 保守回退」）：候选表过 `berry_iprofile::profile_table_valid` → 整表拷入安装槽，返 `true`；违表 → 安装槽整体回落 `FALLBACK_PROFILE_TABLE`（宁可不省、不可错放），返 `false`。整表换装禁半表/增量——列间自洽必须一次成立。

### `profile_table_reset()`
> intent | 运行时 IntentProfile 表复位回手表缺省表（测试/boot 收口面）。

### `snapshot(t: &Task, now_ns: u64) -> (MsgIntent, SnapOut)`
> intent | send 侧快照：发送者 `intent_effective` 打包进消息头（fastpath 增量 = 一次读 + 一次原子加）。

### `settle(t: &mut Task, m: MsgIntent, opt_out: bool, now_ns: u64) -> SettleOut`
> intent | recv 侧结算（slowpath，dequeue 即结算）：每消息重导——借入（六档之 4）与超帽一律回落 declared。

**六档常量**：

| 常量 | 值 | 档位 |
|------|-----|------|
| `INTENT_UNSPECIFIED` | `0x00` | 未声明（默认） |
| `INTENT_LATENCY_CRITICAL` | `0x01` | 延迟临界 |
| `INTENT_INTERACTIVE` | `0x02` | 交互 |
| `INTENT_UTILITY` | `0x03` | 效用 |
| `INTENT_BACKGROUND` | `0x04` | 后台 |
| `INTENT_MAINTENANCE` | `0x05` | 维护 |

**预算常量**：`INTENT_HOP_MAX = 8` ｜ `INTENT_HOP_BUDGET_NS = 50ms` ｜ `INTENT_CHAIN_BUDGET_NS = HOP_BUDGET × HOP_MAX`。

### tierface 首接（tier.rs，Wave 2BU/2BV/2BX/2BY/2BZ/2CA/2CB）

`berry-tierface` 的调度侧首接——`HardwareCaps`（CPU 面：在线核数 + 最快核归一化算力 + 性能域对称位；其余维度暂取保守零值）→ `CpuSchedTier` → `SchedPolicy.timer_slack_utility_us / timer_slack_bg_us` + `SchedPolicy.eas_hetero_enabled` + `SchedPolicy.ai_advisor_enabled` + `SchedPolicy.prefer_tail_latency_guard` + `SchedPolicy.slice_hz` + `SchedPolicy.fair_band_strict_bg` + `SchedPolicy.aggressive_deep_idle`。消费面 = `intent::timer_slack_ns_for_intent` 的 UTILITY/BACKGROUND 两档（init 前恒 0 → 回落 iprofile 表值；init 后 = 平台分级投影）、`place()` 的 EAS 臂拓扑门（对称拓扑无能量收益——Linux 同律）、`0x83 policy_bind` 的**写面** AI advisor 门（`C0`/`C1` 及热临界/电量储备态禁写——STATUS 只读不受门）、`idle_loop` 的 C-state 退出延迟帽（C4 服务器众核尾延迟守卫——C2 150µs）、bootparams `sched_slice_hz` **缺席臂**的 `slice_hz` 平台分级缺省（`main.rs::tierface_early_slice_hz` 从 DTB `/cpus` 早读——C3 20Hz / 其余 10Hz）、`sched::init` 的 FairBand 后台严格带门（C1/C2 移动与穿戴〔+ 热严重/唤醒洪泛/电量储备态〕自动武装 BACKGROUND 带预算——quota/period 走 iprofile 表行，已武装槽不覆写〔bootparams 显式配置优先〕）与 `idle_loop` 的 C-state 选档输入偏置（C1 小核穿戴——预测驻留 ×2，更深 C-State 提前回本；`record_idle_wake` 实测回喂不吃倍率）。LC/IA/UNSPEC/MAINT 四档仍走 iprofile 表值。

#### `tier_init()`
> tier | 初始化（`sched::init` 内调用一次；EM 注册后、首任务 spawn 前）：HAL `nr_cpus/capacity` + EM 对称位 → `HardwareCaps` → `SchedPolicy` → 静态存（ns）。16 核对称 1024 容量 → `C3HighMulti` → utility 3ms / bg 50ms；1 核 1024 → `C0LowSingle` → 10ms / 20ms。

#### `sched_policy_from_caps(caps: &HardwareCaps) -> SchedPolicy`
> tier | 纯投影：`HardwareCaps` → `SchedPolicy`（`classify` + `derive_policies` 常态压力——ktest 可用合成 `HardwareCaps` 直测，不触 HAL/EM）。

#### `slack_utility_ns() -> u64`
> tier | 读平台分级 utility slack（ns；`init` 前恒 0）。

#### `slack_background_ns() -> u64`
> tier | 读平台分级 background slack（ns；`init` 前恒 0）。

#### `eas_hetero_enabled() -> bool`
> tier | 读 EAS 异构拓扑门（`init` 前恒 `true`——ktest 纯函数面零漂移；`init` 后 = `SchedPolicy.eas_hetero_enabled`。`place()` 路由面消费；`eas_place`/`eas_pick_place` 决策面不吃——`test_eas_place` 纯函数面零漂移）。

#### `ai_advisor_enabled() -> bool`
> tier | 读 AI advisor 策略门（`init` 前恒 `true`——ktest 纯函数面零漂移；`init` 后 = `SchedPolicy.ai_advisor_enabled`。`0x83 policy_bind` **写面**消费：COMMIT/PROMOTE/DEMOTE/UNBIND/SHADOW_COMMIT 一律 `-EACCES`；STATUS 只读不受门；**op=7 PROFILE_COMMIT 不吃本门**——平台档位面非 AI 策略注入，资格仍由 auth MANAGE 门把守）。

#### `prefer_tail_latency_guard() -> bool`
> tier | 读众核尾延迟守卫（`init` 前恒 `false`——ktest 纯函数面零漂移；`init` 后 = `SchedPolicy.prefer_tail_latency_guard`。C4 服务器对称众核档恒 `true`）。

#### `idle_lat_constraint_ns_of(policy: &SchedPolicy) -> u64`
> tier | 纯投影：`SchedPolicy` → idle C-state 退出延迟帽（ns）。`prefer_tail_latency_guard`（C4 众核）→ `DEFAULT_ARM_CSTATES[2].exit_lat_ns`（150µs——拦下 C3 簇下电 600µs）；其余档（含 `aggressive_deep_idle` 的 C1 穿戴）→ `u64::MAX`（TEO/Menu 按预测驻留自然选最深档）。

#### `idle_lat_constraint_ns() -> u64`
> tier | 读当前平台分级投影的 idle C-state 退出延迟帽（ns；`init` 前恒 `u64::MAX`——ktest 纯函数面零漂移）。消费点 = `idle_loop` 的 `select_idle_cstate` 第三参（`TeoIdleGovernor::select_cstate` 的 `lat_constraint_ns`）。

#### `fair_band_strict_bg() -> bool`
> tier | 读 FairBand 后台严格带门（`init` 前恒 `false`——ktest 纯函数面零漂移；`init` 后 = `SchedPolicy.fair_band_strict_bg`。C1/C2 移动与穿戴〔+ 热严重/唤醒洪泛/电量储备态〕恒 `true`；C3/C4 恒 `false`。`sched::init` 消费：严格档自动武装 BACKGROUND 带预算——quota/period 走 iprofile 表行〔40ms / 250ms〕，已武装槽不覆写〔bootparams 显式配置优先〕）。

#### `aggressive_deep_idle() -> bool`
> tier | 读激进深睡档（`init` 前恒 `false`——ktest 纯函数面零漂移；`init` 后 = `SchedPolicy.aggressive_deep_idle`。C1 小核穿戴恒 `true`；其余档恒 `false`）。消费点 = `idle_loop` 的 `select_idle_cstate` 输入面。

#### `idle_residency_scale() -> u64`
> tier | 读 idle C-state 选档的预测驻留倍率（`init` 前恒 1——ktest 纯函数面零漂移；`init` 后：C1 穿戴 = 2〔激进深睡——更深 C-State 提前回本〕，其余档 = 1）。消费点 = `idle_loop` 调 `select_idle_cstate` 前对 `next_timer_ns` 的 `saturating_mul`——只偏置选档输入，不改 `record_idle_wake` 的实测回喂。

#### `timer_coalesce_enabled() -> bool`
> tier | 读 **timer slack 网格聚合门**（Wave 2CI——`block_current` 的 `timer_slack_defer_for_intent_coalesce` 消费面）。运行期设备情况自适应判据（任一命中即开）：`aggressive_deep_idle` / `RuntimePressure.thermal_level >= THERMAL_SEVERE` / `RuntimePressure.power_mode >= POWER_MODE_AOD` / `RuntimePressure.power_reserve` / `RuntimePressure.wake_flood_active`。只影响 UTILITY/BACKGROUND/MAINTENANCE 三档（交互/LC/UNSPECIFIED 恒精确）；门关时 `block_current` 走旧 `timer_slack_defer_for_intent`（现役行为逐位零漂移）。

#### `runtime_pressure() -> RuntimePressure`
> tier | 读当前运行期压力快照（Wave 2CH——整份拷贝；缺省 = `nominal`）。读窗内不受后续换装影响。

#### `set_runtime_pressure(p: &RuntimePressure) -> SchedPolicy`
> tier | 运行期压力换装 + 即时重投影（Wave 2CH——「该省电时省电、该爆发时爆发」的自适应面）：整份换装 12B 压力快照 → `HardwareCaps` × 新压力 → `SchedPolicy` → 全部静态存同步刷新（utility/bg slack、EAS 拓扑门、AI advisor 门、尾延迟守卫、FairBand 严格后台、激进深睡）。返回刷新后的 `SchedPolicy`（调用方对账/遥测消费）。

#### `runtime_pressure_reset()`
> tier | 运行期压力复位回常态无压力快照（`nominal`）+ 重投影（测试/boot 收口面）。

#### `runtime_placement_bias() -> u8`
> tier | 读**运行期设备情况 → EAS 放置偏置**（Wave 2CL——「该省电时省电」的放置面）：热严重 / 熄屏 AOD / 电量储备任一命中 → `1`（偏 little——小核散热压力小 / 无交互面能效优先）；nominal / 唤醒洪泛 / 内存压力 → `0`（无偏置——洪泛与内存压力是「降频」不是「改放置」）。消费点 = `eas_place` 在 policy placement hint **无意见（0）**时取本值作 hint（显式 hint 1/2 不被覆写——策略面优先于设备情况偏置）。

#### `sched_policy_from_caps_and_pressure(caps: &HardwareCaps, pressure: &RuntimePressure) -> SchedPolicy`
> tier | 纯投影：`HardwareCaps` × 运行期压力 → `SchedPolicy`（ktest 可用合成 `HardwareCaps` 与压力快照直测，不触 HAL/EM）。

### dvfs 运行期压力（dvfs.rs，Wave 2CK）

**运行期设备情况 → DVFS 频率帽**（「该省电时省电、该爆发时爆发」的功耗预算自适应面）——`set_runtime_pressure` / `runtime_pressure_reset` 在整份换装 + 即时重投影的同一窗内同步落 DVFS 频率帽；`tier_init` 常态路径不调本面（nominal 因子 1024 = 无帽零漂移）。

#### `runtime_pressure_factor(p: &RuntimePressure) -> u32`
> dvfs | 纯函数：运行期压力 → Q10 定点缩放因子（1024 = 不限）。判序取最严重档：`thermal_level >= THERMAL_CRITICAL` 或 `power_reserve` → **256**（25%）；`thermal_level >= THERMAL_SEVERE` 或 `power_mode >= POWER_MODE_AOD` → **512**（50%）；`wake_flood_active` 或 `mem_pressure >= 2` → **768**（75%）；其余（nominal）→ **1024**。ktest `test_runtime_pressure_dvfs` 直测。

#### `apply_runtime_pressure(p: &RuntimePressure)`
> dvfs | 独立发布运行压力比例，不写 `CAP_SRC_POWER` 或其余四个绝对上限。每个物理域按 `fmax × factor / 1024` 与五路非零绝对帽取小。`factor == 1024` 只解除比例限制。层级查询取当前在线域的最大 `fmax` 计算压力上限，拓扑改变不沿用已离线快簇的旧值。调用点 = `tier::set_runtime_pressure` / `tier::runtime_pressure_reset`。

### dvfs 频率帽来源（dvfs.rs，Wave 2CO）

#### `CAP_SRC_PM: usize`
> dvfs | 频率帽来源常量：**PM governor 服务终裁**（`berry-power` 常驻循环每 50ms 经 0x65 `power_cap_commit` 逐层提交 `FreqPlan` 目标频）。与 `CAP_SRC_POWER` 分席——绝对功率墙、运行压力比例与用户态服务终裁互不覆盖；聚合面取非零最小值（0 = 无限制）。

**类型 re-export**：`HardwareCaps`（`berry_tierface` 单源；`sched` 消费面）。

---

## 九、oneshot 收紧律（oneshot.rs）

忙核 arm-to-nearest-deadline（CP-17 前置子件，c3022903b）——tick/授片两臂共用的纯决策律单源，host 钉板 `sched/host/oneshot_law_test.rs`（`just test-oneshot`，rustc 直编同源编译）；无 HAL/asm 依赖，纯 core 面。v1.8 补漏登（A 线审计 §4——v1.7 升版时该文件在途未并）。

### `tighten_deadline(nearest: Option<u64>, armed: u64) -> Option<u64>`
> oneshot | 收紧律：已知最近到期超时 `nearest` 与现编程截止 `armed`，**仅当 `nearest` 严格早于 `armed` 才收紧**（`Some(d)`），否则 `None` 保持现臂（无到期/不更早 → 周期 tick 兜底已在场）——方向性与 `arm_slice` 的 S-6 单调夹取同向，只在「更早」方向移动、永不推迟；`nearest ≤ now` 过期值合法（compare 立即成立即醒，回环 `expire_timeouts` 承接）；`nearest == armed` 同值幂等不重臂。消费臂两处（sched.rs）：`on_irq_tick` 的 `expire_timeouts` 之后（tick 处理器 oneshot 化）+ `block_current` 忙核授片臂——两臂合璧后 CVAL 恒 ≤ 最近已知截止，睡眠唤醒粒度从 1 slice 收紧到真 deadline（R-1 δ 塌缩 16.5-33.1× 实测在册）。

---

## 十、观测统计（stats.rs）

per-band picks/runtime + per-intent picks 计数面（OBS-01，5131ebcd——SMP 双核验证批观测面，2026-11-16 经 c3717d95c 跨根收口入 base；v1.11 补登——第 14 文件，该文件 v1.10 时点尚不存在）。读出口纯计数（Relaxed 累加），telemetry/DUMP 消费面预留。

### `band_picks(band: u8) -> u64`
> stats | per-band pick 计数读出口（telemetry/DUMP 消费面预留）。

### `band_runtime(band: u8) -> u64`
> stats | per-band 累积 runtime 读出口（CNTVCT 周期数）。

### `band_overruns(band: u8) -> u64`
> stats | **Wave 2DF（CP-14 超支可观测首刀）**：per-band 预算**首越线**累计读出口（`band::consume` 返 true 的次数——每期至多一次；翻期清零后下期再越线再计）。全局单账（非 per-CPU 分片）：越线是**带级事件**而非出选/计时热路径，跨核同窗 `fetch_add` 竞争可忽略（`band.rs::CONSUMED` 同裁决——系统级观测信号，非 per-CPU 决策输入）。`SCHED` 周期串口行的非零带账追加 `ovr=N`（零值省略——现役常态不带预算，行宽不膨胀）。

### `intent_picks(intent: u8) -> u64`
> stats | per-intent pick 计数读出口。

---

## 附：自旋锁（spin.rs）

`SpinLock`（TTAS：CAS 入主，失败转廉读自旋让出总线）——lib.rs 未列 `pub use`，经 `berry_sched::spin::` 路径可达。


### `SpinLock::new() -> Self` `const`
> spin | const 构造（static / `Runqueue::new` 组合用）。

### `SpinLock::acquire(&self)`
> spin | 取锁（TTAS：CAS 入主，失败转廉读自旋让出总线）。

### `SpinLock::release(&self)`
> spin | 放锁。

---

## 统计

| 文件 | pub fn | 归组 |
|------|--------|------|
| sched.rs | 146（v1.28.18：Wave 2CW CP-19 reserved_cpu +3——`set_reserved_cpu`/`reserved_cpu`/`topo_reserved_mask`〔bootparams 第五键的内核侧落点与保留核位图读出口〕；v1.28.17：Wave 2CS CP-19 llc_mask +1——`topo_llc_mask`〔每核同 LLC 域位图读出口——v1 源 = EM 域 `cpu_mask` ∩ 在线掩码，真机 DT/CLIDR 后换真源〕；v1.27：遥测环分子先行律 +1——`note_switch_kt`〔ktest 直调口，unsafe——141→142〕；v1.26：多核延杀刀 +20——观测面五个 `kill_pending_total`/`kill_kicks`/`kill_harvests`/`kill_ckpt_counts`/`kill_tick_at_expiry`、ktest、探针口十二个〔八 safe 八 unsafe〕、出选资格口 `eligible_kt`、让出臂走证 `yield_park_arms`〔全 safe〕与让出臂收尾口 `yield_park_finalize_kt`〔unsafe——121→141〕；v1.24：系统调用结构锁窗出口与退出钩子入口只按锁位清账 +1——`assert_exit_hook_windows_closed_kt`〔ktest 直调口，全 safe——120→121〕；v1.23：调度域小刀四把与回收排水刀 +10——`sleepq_check`/`dl_on_ring_walk_kt`/`current_set_kt`/`set_reap_pending_hook`/`reapq_len_cpu`/`reapq_len_reaped`/`reapq_len_reaped_cpu`/`reapq_overflow_total`/`reapq_kicks`/`reapq_push_kt`〔九 safe 一 unsafe——110→120〕；v1.22：门控舰队的放置目标 +2——`set_fleet_cpu`/`fleet_hits`〔放置目标与采纳数；全 safe 非 const——108→110〕，另补录 2026-11-24 之后入轨而漏迁的 14 条；v1.21：TLS 寄存器协议刀 ca8e1a1b8 `try_prepare_user`/`try_spawn_user` 签名各扩 `tls: [usize; 4]`〔计数不动〕；v1.20：w38 F1 保命批 +1——`sq_is_held`〔01a194159 SLEEPQ 持有查询面——kernel 跨层析构锁序判别，`sq_lock` 姊妹查询形〕；v1.19：遥测 op=4 刀 +1——`for_each_inflight_task`〔2310da74c 全体在役三并集遍历，0x84 op=4 快照基座，`for_each_runnable` 姊妹形〕；v1.18：机会五③密度账本化 +2——`density_reclass_kt`/`dens_on_ring_walk_kt`〔e547df7da ktest 跨 crate 出口对，生产唯一调用者 settle 锁包臂/integrity 金丝雀〕；v1.15：醒源刀 `nearest_dl_throttle_wake`+`nearest_deadline_park` 两 fn，含重数勘正；v1.10：水通管道〔10297ac22〕+2——`eas_pick_place`/`eas_place`〔EAS 放置面，归四〕；v1.11：跨根收口 +2——`current_task_name`〔cbox 读面，037ea2e1〕/`throttle_yield_due`〔F5 限流垄断者强制让点判据，02634905〕；v1.12：F3/F4 +3——`try_rq_lock`/`try_rq_unlock`〔0d02a3db 非阻塞 RQ 锁〕/`steal_band_rank`〔c1f695be F4 band 感知偷取排序〕） | 一、调度核心（EAS 放置双 fn 归四） |
| policy.rs | 23（v1.25：留底与还原 +2——`bind_stashed`/`restore_stash_if_gen`〔全 safe——21→23〕；v1.24 补登 +1——`unbind_if_gen`〔fe3351c4a ai_probe 刀 2026-12-04 入轨，升版漏迁；全 safe——20→21〕；v1.23：调度审计 S22 钉板 +3——`hazard_set_kt`/`hazard_get_kt`/`active_slot_kt`〔ktest 直调口，全 safe——17→20〕；v1.12：F4 +1——`placement_hint_ungated`〔c1f695be ungated 直读出口，消费面接线在途〕） | 二、策略服务 |
| band.rs | 12（v1.28.16：Wave 2CP admission band 项 +1——`total_util_q12`〔CP-14 M5 补写：全武装带 Σ quota×4096/period 的 Q12 冷配置镜像读出口〕；v1.14：机会四 `quota_cycles_of` +1〔武装槽 quota 镜像读〕；v1.11：跨根收口 +3——`any_armed`/`lazy_enforce`〔5131ebcd SMP-01 F1 lazy 执法门〕/`nearest_throttle_wake`〔02634905 F5 醒源面〕） | 三、层级预算 |
| em.rs + util.rs | 7 + 8（+sched.rs EAS 放置 2 fn v1.10 起归本组；v1.11：util.rs +1——`util_idle_fold`〔5131ebcd SMP-01 F2 park 核 util 冻结修〕；v1.12：em.rs +1——`em_max_capacity_of_cpu`〔dcf359c5 CP-09 overutil 域修〕） | 四、EAS 能效 |
| hdr.rs | 8（+`pub use` re-export 族：`bucket_of`/`bucket_upper`/`rank_of`/`Hdr`·`CpuHdr` 全方法单源 `berry_hdrface`） | 五、测量 |
| task.rs | 5（v1.21：TLS 寄存器协议刀 ca8e1a1b8 `new_user_with_as`/`try_new_user_with_as` 签名各扩 `tls: [usize; 4]`〔计数不动〕） | 六、任务 |
| runqueue.rs | 13（v1.28.18：Wave 2CW CP-19 reserved_cpu +3——`Topo::set_reserved_cpu`/`clear_reserved`/`reserved_mask`〔保留核位图读写〕；v1.18：机会五③密度账本化 +3——`int_count`/`util_count`〔e547df7da 密度账本读对，偷取快照两 load 消费〕/`resync_density`〔洗账面——仅测试/诊断用〕；v1.13：退役的 `has_eff_above_filtered` 系 `pub(crate)` 不在机提口径——计数不动） | 七、环形队列 |
| intent.rs | 10（+`pub use` re-export 族：`intent_valid` 单源 `berry_intface`；G5 前 2——timer slack 三 fn 前为 4，v1.9 补 CP-11 族；v1.28.1 补 per-intent 二 fn〔timer_slack_ns_for_intent/timer_slack_defer_for_intent〕；v1.28.9 补 Wave 2CG 运行时换装三 fn〔profile_table_snapshot/profile_table_install/profile_table_reset〕） | 八、intent |
| spin.rs | 4（v1.16：探针族退役 −1 set_spin_bark；v1.12：F3 +1——`SpinLock::try_acquire`〔0d02a3db 非阻塞尝试获取〕） | 附 |
| oneshot.rs | 1 | 九、oneshot 收紧律（v1.8 补登——c3022903b） |
| stats.rs | 4（v1.28.22：Wave 2DF CP-14 超支可观测首刀 +1——`band_overruns`〔per-band 预算首越线累计读出口——`SCHED` 行 `ovr=` 消费面；全局单账，越线是带级事件非热路径〕；v1.11 补登第 14 文件——`band_picks`/`band_runtime`/`intent_picks`〔5131ebcd OBS-01 观测面〕） | 十、观测统计 |
| class.rs | 21（v1.28.19：Wave 2CZ CP-10 uclamp 内核写通道 +2——`set_uclamp_floor`/`uclamp_floor`〔全局 UClamp 下限——0x66 `power_uclamp_commit` 的内核侧落点；不破 per-task `uclamp_max` 钳位〕；v1.22：内核小刀第二批评审清偿 a8236287 +1——`prime_tick_base`〔手驱样本的 tick 记账基准打底；全 safe 非 const；2026-11-26 入轨晚于 v1.21 升版窗，本版补登——18→19〕；v1.17：grant_cycles_of +1（+trait 5 法；v1.13：机会一② +1〔`pick_next_preempt`——末笔合并 1e7872196 形胜替换为 W3-Q93 `pick_next_if_above`，现册即该 fn〕；v1.10：水通管道〔10297ac22〕+4——`class_of_task`/`FairBand::yield_slice_return`/`TaskClass::yield_slice_return`/`TaskClass::band`；v1.11：跨根收口〔e648147a 第五轮终验〕+8——`FairBand::quantum_cycles`/`period_cycles`/`arm`/`consume`/`period_check`/`throttle_all`/`unthrottle_all` + `TaskClass::grant_cycles`） | 一、调度核心 |
| stuck.rs | 9（v1.22 补录第 15 文件——卡死点名面的注册、开关、探针与 ktest 读面，全 safe 非 const） | 十、观测统计（文末补录） |
| lib.rs | 0（`pub use` 根） | — |
| **合计** | **299** | ｜ 含 `unsafe` 23、`const` 4、`extern "C"` 5（同口径机提，含补录件；v1.28.19〔2026-12-09，原地追记不升版——Wave 2CZ CP-10 uclamp 内核写通道〕：class.rs +2 pub fn——`set_uclamp_floor`/`uclamp_floor`（全局 UClamp 下限——0x66 `power_uclamp_commit` 的内核侧落点；不破 per-task `uclamp_max` 钳位），全 safe 非 const，295→297；v1.28.18〔2026-12-09，原地追记不升版——Wave 2CW CP-19 reserved_cpu〕：sched.rs +3 pub fn——`set_reserved_cpu`/`reserved_cpu`/`topo_reserved_mask`（bootparams 第五键的内核侧落点与保留核位图读出口）+ runqueue.rs +3 pub fn——`Topo::set_reserved_cpu`/`clear_reserved`/`reserved_mask`（保留核位图读写），全 safe 非 const，289→295；v1.28.17〔2026-12-09，原地追记不升版——Wave 2CS CP-19 llc_mask〕：sched.rs +1 pub fn——`topo_llc_mask`（每核同 LLC 域位图读出口——v1 源 = EM 域 `cpu_mask` ∩ 在线掩码，真机 DT/CLIDR 后换真源），全 safe 非 const，288→289；v1.28.16〔2026-12-09，原地追记不升版——Wave 2CP admission band 项〕：band.rs +1 pub fn——`total_util_q12`（CP-14 M5 补写：全武装带 Σ quota×4096/period 的 Q12 冷配置镜像读出口——deadline admission 头寸显式含 band 预算项），全 safe 非 const，287→288；v1.28.15〔2026-12-09，原地追记不升版——Wave 2CO PM governor 写面首刀〕：dvfs.rs +1 pub const——`CAP_SRC_PM`（PM governor 服务终裁与 runtime pressure 内核自适应分席——4→5 来源，聚合面取非零最小值；0x65 `power_cap_commit` 内核聚合点写面首环闭合），全 safe 非 const，286→287；v1.28.14〔2026-12-09，原地追记不升版——Wave 2CL 运行期设备情况 → EAS 放置偏置〕：tier.rs +1 pub fn——`runtime_placement_bias`（热严重 / 熄屏 AOD / 电量储备 → 1〔偏 little〕；nominal / 洪泛 / 内存压力 → 0——`eas_place` 在 policy hint 无意见〔0〕时消费，显式 hint 不被覆写），全 safe 非 const，285→286；v1.28.13〔2026-12-09，原地追记不升版——Wave 2CK 运行期设备情况 → DVFS 频率帽〕：dvfs.rs +2 pub fn——`runtime_pressure_factor`（纯函数：运行期压力 → Q10 定点缩放因子，判序取最严重档）与 `apply_runtime_pressure`（逐 DVFS 层级按 fmax 折算频率帽，走 CAP_SRC_POWER 槽；`set_runtime_pressure`/`runtime_pressure_reset` 同窗落账），全 safe 非 const，283→285；v1.28.12〔2026-12-09，原地追记不升版——Wave 2CJ timer_set 三元组〕：sched.rs +2 pub fn——`set_current_timer_slack`（覆写当前任务的 timer slack 帽）与 `clear_current_timer_slack`（清回 MAX——一次性收口），全 safe 非 const，281→283；v1.28.11〔2026-12-09，原地追记不升版——Wave 2CI timer slack 网格聚合编排〕：tier.rs +1 pub fn——`timer_coalesce_enabled`（运行期设备情况自适应门：激进深睡 / 热严重 / 熄屏 AOD / 电量储备 / 唤醒洪泛任一命中即开）与 intent.rs +1 pub fn——`timer_slack_defer_for_intent_coalesce`（全局帽帽住 IntentProfile 表值 → 网格对齐聚合；`block_current` 门开消费），全 safe 非 const，279→281；v1.28.10〔2026-12-09，原地追记不升版——Wave 2CH 运行期压力换装〕：tier.rs +4 pub fn——`runtime_pressure`（读当前运行期压力快照）、`set_runtime_pressure`（整份换装 + 即时重投影）、`runtime_pressure_reset`（复位回 nominal）与 `sched_policy_from_caps_and_pressure`（纯投影：`HardwareCaps` × 压力 → `SchedPolicy`），全 safe 非 const，275→279；v1.28.9〔2026-12-09，原地追记不升版——Wave 2CG IntentProfile 表运行时换装〕：intent.rs +3 pub fn——`profile_table_snapshot`（拷整表快照）、`profile_table_install`（运行时换装 + sanitize 保守回退）与 `profile_table_reset`（复位回手表表），全 safe 非 const，272→275；v1.28.8〔2026-12-09，原地追记不升版——Wave 2CF EM 默认表全域 32 位〕：em.rs `em_is_symmetric_online` 补入根导出面（全 safe 非 const，271→272）；v1.28.7〔2026-12-08，原地追记不升版——Wave 2CB 激进深睡驻留倍率〕：tier.rs +2 pub fn——`aggressive_deep_idle`（读激进深睡档；C1 穿戴恒 true）与 `idle_residency_scale`（读 C-state 选档预测驻留倍率；C1 = 2、其余 = 1——`idle_loop` 的 `select_idle_cstate` 输入面消费），全 safe 非 const，269→271；v1.28.6〔2026-12-08，原地追记不升版——Wave 2BY 众核尾延迟守卫〕：tier.rs +3 pub fn——`prefer_tail_latency_guard`（读众核尾延迟守卫）/`idle_lat_constraint_ns_of`（纯投影：`SchedPolicy` → idle C-state 退出延迟帽）/`idle_lat_constraint_ns`（读当前平台分级投影的 idle C-state 退出延迟帽；`idle_loop` 的 `select_idle_cstate` 第三参消费——C4 众核帽 C2 150µs），全 safe 非 const，265→268；v1.28.4〔2026-12-08，原地追记不升版——Wave 2BX AI advisor 策略门〕：tier.rs +1 pub fn——`ai_advisor_enabled`（读 AI advisor 策略门；`0x83 policy_bind` 写面消费，`C0`/`C1` 及热临界/电量储备态禁写，STATUS 只读不受门），全 safe 非 const，264→265；v1.28.3〔2026-12-08，原地追记不升版——Wave 2BV EAS 异构拓扑门〕：tier.rs +1 pub fn——`eas_hetero_enabled`（读 EAS 异构拓扑门；`place()` 路由面消费，`eas_place`/`eas_pick_place` 决策面不吃——ktest 纯函数面零漂移），全 safe 非 const，263→264；v1.28.2〔2026-12-08，原地追记不升版——Wave 2BU tierface 首接〕：tier.rs 新文件 +4 pub fn——`tier_init`（初始化：HAL/EM → `HardwareCaps` → `SchedPolicy` → 静态存）/`sched_policy_from_caps`（纯投影：`HardwareCaps` → `SchedPolicy`）/`slack_utility_ns`（读平台分级 utility slack ns）/`slack_background_ns`（读平台分级 background slack ns），全 safe 非 const，另 re-export `HardwareCaps`；`intent::timer_slack_ns_for_intent` 的 UTILITY/BACKGROUND 两档改读该投影（init 前恒 0 → 回落 iprofile 表值），259→263；v1.28.1〔2026-12-08，原地追记不升版——Wave 2BT per-intent timer slack 二 fn 入册〕：intent.rs +2 pub fn——`timer_slack_ns_for_intent`（表值读取）/`timer_slack_defer_for_intent`（全局帽帽表值的 LATE-only 分级顺延，`block_current` 消费面），全 safe 非 const，257→259；v1.27：遥测环分子先行律 sched.rs +1——256→257，ktest 直调口入 unsafe；v1.26：多核延杀刀 sched.rs +20——236→256，延杀的八个 ktest、探针口与让出臂收尾口入 unsafe；v1.25：留底与还原 policy.rs +2——234→236；v1.24：系统调用结构锁窗出口只按锁位清账 sched.rs +1、policy.rs 补登 +1——232→234；v1.23：v1.23：调度域小刀四把与回收排水刀 sched.rs +10、policy.rs +3——219→232，`reapq_push_kt` 入 unsafe；v1.22：门控舰队的放置目标 sched.rs +2 `set_fleet_cpu`/`fleet_hits` + 内核小刀第二批评审清偿 a8236287 class.rs +1 `prime_tick_base`——217→219；v1.22：门控舰队的放置目标 sched.rs +2 `set_fleet_cpu`/`fleet_hits` + 内核小刀第二批评审清偿 a8236287 class.rs +1 `prime_tick_base`〔补登〕+ 2026-11-24 之后入轨而漏迁的 23 条补录——全 safe 非 const，193→219；v1.21：TLS 寄存器协议刀 ca8e1a1b8 sched.rs 2 fn + task.rs 2 fn 扩 `tls` 参〔纯签名面，计数不动〕；v1.20：w38 F1 保命批 01a194159 sched.rs +1 `sq_is_held`〔全 safe 非 const——192→193〕；v1.19：遥测 op=4 刀 2310da74c sched.rs +1 `for_each_inflight_task`〔全 safe 非 const〕；v1.18：机会五③密度账本化 e547df7da +5——runqueue 密度账本读对/洗账 + sched ktest 出口对，全 safe 非 const〔→191〕；v1.17：预算授片 class +1〔→186〕；v1.16：探针族退役 spin −1〔→185〕；v1.15：醒源刀 sched +2〔185→186，含机提重数勘误〕；v1.14：机会四 band +1 `quota_cycles_of`〔182→183〕，全 safe 非 const；v1.13：机会一② class +1 `pick_next_preempt`〔181→182〕——退役的 `has_eff_above_filtered` 系 `pub(crate)` 不计，runqueue 7 不动，新 fn safe 非 const；v1.12：SMP-01 F3/F4 + CP-09〔0d02a3db/c1f695be/dcf359c5〕+6 fn 后 181——`spin::try_acquire`/`sched::try_rq_lock`/`try_rq_unlock`〔F3 撕裂窗〕+ `sched::steal_band_rank`/`policy::placement_hint_ungated`〔F4 偷取/wake〕+ `em::em_max_capacity_of_cpu`〔CP-09 域修〕，六 fn 全 safe 非 const；系统审计 S2 补录五条已并入，180 系漏计 CP-09 一 fn；v1.11 的 175 为 F3/F4/CP-09 前时点；v1.11：跨根收口〔c3717d95c，2026-11-16〕+17 fn 后 175——`class_of_task` 前十五笔见版本行；e648147a〔class.rs 8→16〕+ 5131ebcd〔band.rs 7→10 + stats.rs 新档 3 + util.rs 7→8〕+ 02634905〔sched.rs 82→84〕+ 037ea2e1〔sched.rs `current_task_name`〕，十七 fn 全 safe 非 const；v1.10 的 158 为跨根收口前时点；v1.10：水通管道〔10297ac22，2026-11-16 经 63fbca1c9 合流入 base〕+6 fn 后 158——`class_of_task`/`FairBand::yield_slice_return`/`TaskClass::yield_slice_return`/`TaskClass::band`〔class.rs 4→8〕+ `eas_pick_place`/`eas_place`〔sched.rs 80→82，归四〕，全 safe 非 const；v1.9 的 152 为水通管道前时点；v1.9：调度深水区收官〔988944e09〕`intent.rs` +3 fn——`set_timer_slack_ns`/`timer_slack_ns`/`timer_slack_defer`〔CP-11 §3.8 系统缺省 timer slack 族，全 safe 非 const〕后 152——v1.8 的 149 为 timer slack 前时点；v1.8：补登 oneshot.rs `tighten_deadline`〔第 13 文件，safe〕后 149——v1.7 的 148 为该件在途未并时点，A 线审计 §4 收口；v1.7：调度终窗〔01cd881b〕+4 fn 后 148——`spawn_user_env`〔sched.rs，safe〕/`band_of`〔policy.rs，safe〕/`FairBand::new`〔class.rs，const——const 3→4〕/`class_fair_intent`〔class.rs，safe〕+ `try_prepare_user`/`try_spawn_user` 签名扩 `arg1` 参净计数不变；v1.6 的 144 为终窗前时点；v1.6：P2-2 退出异步化 +1 fn〔`set_reap_post_hook`，safe 非 const〕后 144——v1.5 的 143 为退出异步化前时点；v1.5：PI 形 B〔42a794e0〕+5 fn + G5 intent 缺省档〔345739e1〕+2 fn 后 143——v1.4 的 136 为形 B/G5 前时点，新增 7 fn 全 safe 非 const；v1.4：daa5ef7e perf(pi) 全图重推门控 +2 fn 后 136——v1.3 的 134 为门控前时点；v1.3：W3-Q16 hdrface 外迁后 134——v1.2 的 146 为外迁前时点，const 6→3 = `bucket_upper`/`Hdr::new`/`CpuHdr::new` 三 const 随迁；v1.2：W3-Q13 `intent_valid` 外迁 re-export 后 146，v1.1 的 147 为外迁前时点；const 6 系 v1.1 勘误，v1.0 笔误 5 不回传；W3-Q6 起含 `intent_settle_current_ext`） |

### 补录（2026-11-17 系统审计 S2——34cbd255b 后漏同步五条；v1.12 已并入统计口径，em 域修条目归 §四）

> **签名勘正（2026-11-17 车队窗遗漏审查 wf_c99667d9-89a 捕获）**：本补录块原四条签名（`steal_band_rank`/`try_rq_lock`/`try_rq_unlock`/`placement_hint_ungated`）系按名凭空拼形——各 fn 自引入笔起源码从未长成所抄形状（`git show` 逐笔核对坐实），已按 `sched/src/` 现行签名回改；v1.12 头注「六 fn 全量复核」对补录块失实，同批勘正。两条正确者（`SpinLock::try_acquire`、§四 `em_max_capacity_of_cpu`）复核维持。

### `steal_band_rank(band: u8, tgt_int: usize, tgt_util: usize) -> u8`
> sched | F4 band 感知偷取的 band 级排序（STEAL_RANK_COMPAT/DEPRIOR/PROTECT 三常量锚）——偷取候选环排序单源。

### `try_rq_lock() -> Option<bool>`
> sched | F3 非阻塞 RQ 锁（band tick 环扫撕裂窗治理）：可用→扫 / 不可用→跳过，永不 wedge。

### `try_rq_unlock(phys: bool)`
> sched | `try_rq_lock` 的配对解锁。

### `placement_hint_ungated(task_key: u64) -> u8`
> policy | F4 ungated 直读出口。〔审计注：写面在库、声称的消费点 eas_wake_pick 实未读 hint——读面接线不存在，现状如实；接线与否归调度 owner 裁量〕

### `SpinLock::try_acquire(&self) -> bool`
> spin | 自旋锁非阻塞尝试获取（F3 家族）。

### 补录（v1.22——2026-11-24 之后入轨而升版漏迁的 23 条：sched.rs 14、stuck.rs 9；本版并入统计口径）

> 签名与描述由源码现提（描述 = 该函数 doc 注释首行，链接已清洗）；v1.21 升版之后九刀收口、睡眠钉、退出排水与卡死点名几刀各自加了 `pub fn` 而没有同步本文，2026-11-30 多核存量红清偿刀升版时一并补齐。逐条的去向见统计表；stuck.rs 整文件归「十、观测统计」。

### `klock_ops() -> Option<KlockOps>`
> sched | 读锁原语槽的现值（只读口——ktest 临时装探针后恢复测前值用）。

### `revoke_current_aspace(l1_pa: usize) -> bool`
> sched | 撤销当前任务的地址空间快照（根 Vmar 自杀形——`kernel/src/vmar.rs` 拆树步

### `current_aspace() -> (usize, u16, &'static [u8])`
> sched | 当前任务的页表基址 PA、ASID 与调试名（EL0 故障站点取证：与 TTBR0_EL1/

### `set_current_timer_slack(ns: u64)`
> sched | 覆写当前任务的 timer slack 帽（Wave 2CJ——0x63 timer_set 三元组的 slack 槽）。`u64::MAX` = 未覆写（走全局帽/intent 表）；有限值 = 本任务下一次睡眠的显式 slack 帽（LATE-only）。调用点 = `sys_timer_set`（SQ+RQ 锁窗内——与 `block_current` 同窗，无并发撕裂）。

### `clear_current_timer_slack()`
> sched | 清回当前任务的 timer slack 覆写位（`timer_set` 睡醒后的一次性收口——下一次睡眠回到全局帽/intent 表）。幂等（已清再清无漂移）。

### `set_sleep_pin_release_hook(f: unsafe extern "C" fn(pins: *mut usize, n: usize))`
> sched | 注册睡眠钉代放钩子（kernel `syscall::install` 在 ktest 之前调一次）。

### `set_current_sleep_pins(pins: *mut usize, n: usize)`
> sched | 登记当前任务的睡眠钉：`pins` = 调用方内核栈上的钉数组，`n` = 元素

### `clear_current_sleep_pins()`
> sched | 清当前任务的睡眠钉登记（等待与供给各号唯一出口、放钉之前调——

### `release_sleep_pins_of(t: *mut Task) -> usize` `unsafe`
> sched | 退出路径代放任务 `t` 登记的睡眠钉（群杀两臂与自退尾共用）：先清登记

### `departed_store(t: *mut Task)` `unsafe`
> sched | 把正在自退的当前任务存进本核离场槽。槽里若已有一枚，旧占位者此刻必已

### `departed_flush()` `unsafe`
> sched | 恢复点冲刷：取本核离场槽压 REAPQ（槽空 = 零动作）。此刻槽里的任务已

### `departed_flush_hook()` `unsafe` `extern "C"`
> sched | departed_flush 的 C-ABI 包装——arch 两个首切蹦床经 `FIRST_RUN_HOOK` 槽

### `reapq_pending() -> bool`
> sched | REAPQ 是否有积压——kernel 侧 SVC 派发尾回收钩子（`process::exit_reclaim_svc_tail`）的免锁慢路门。v1.23 起读的是**本核槽**（REAPQ 每核一份）：回写点 = 本核自己的排水，单边漏读只有「对核压进来的杀链条目恰落门后」一种，至多迟一拍。

### `reapq_len() -> usize`
> sched | 本核 REAPQ 槽在册条数（只读口——ktest 对拍注册件单拍上限用；v1.23 起 = 本核槽，核号经 `reapq_len_cpu` 指定）。`REAPQ_LEN` 是 Relaxed 原子：弹出侧持 REAPQ 锁读改写；本读只用于断言与诊断，不作快照一致性依据。

### `reapq_len_cpu(cpu: usize) -> usize`
> sched | 核 `cpu` 的 REAPQ 槽占用数读口（v1.23；回收排水刀——REAPSMP 探针读副核槽；域外核号钳位到尾槽，与压队/排水同一路由）。Relaxed 快照：非锁窗内真值，只供增长型与上界型断言。

### `reapq_len_reaped() -> (usize, usize)`
> sched | 本核 REAPQ 槽的「（占用数，累计排水数）」读口——两段出自同一次原子读（v1.23）。消费面是 ktest（`REAP-K` / `REAPOV-K` 的累计排水断言）。Relaxed 快照。

### `reapq_len_reaped_cpu(cpu: usize) -> (usize, usize)`
> sched | 核 `cpu` 的 REAPQ 槽「（占用数，累计排水数）」读口（v1.23）。REAPSMP 探针第二幕：压队前后两个读数的「占用数增量加累计排水增量」是这一批落进该槽的枚数下界；压队之后「累计排水增量不小于压队后读数的占用数」即那批条目已被排掉。Relaxed 快照。

### `reapq_overflow_total() -> usize`
> sched | REAPQ 溢出累计读口（v1.23；调度审计 S06 的计数面——ktest 与 REAPLB churn 探针以「探针前后差值为零」判没有新的溢出）。

### `reapq_kicks(cpu: usize) -> usize`
> sched | REAPQ 发往核 `cpu` 的跨核踢累计数读口（v1.23；域外核号钳位到尾槽）。Relaxed 快照，只供增长型断言（REAPSMP 探针第二幕）。

### `reapq_push_kt(t: *mut Task) -> ReapPut` `unsafe`
> sched | ktest 专用压队口（静音形，v1.23）：把一个手搭的任务盒经 `reapq_push` 压进 REAPQ，把裁决（`ReapPut`——入队是否跨核踢、溢出的 loud 与分路〔同步释放或泄漏〕）原样回给调用方。槽路由与分路同生产口（条目是 current 落本核槽，否则按 `home_cpu` 落家核槽）；溢出不打 loud 行——冒烟的见行即红助手对 `reapq overflow` 行零容忍。契约：IRQ 屏蔽窗内调用，`t` 独占，回执为溢出且 `leak` 为假时 `t` 已被释放。

### `reap_drain_bounded(max: usize) -> usize`
> sched | reap_drain 的带上限形（SVC 派发尾回收驱动点专用）：从队尾弹出至多

### `kill_pending_total() -> usize`
> sched | 全系统在册的延杀待办数（观测与 ktest；v1.26）。多核延杀刀：首标成功加一、消费成功减一；群杀收口后须回零——不回零 = 有带标者漏消费。

### `kill_kicks(cpu: usize) -> usize`
> sched | 延杀踢的发送计数（按目的核；域外核号钳位到尾槽）。只记发送、不记到达；探针与 ktest 的「踢走了」判据。

### `kill_harvests(cpu: usize) -> usize`
> sched | 闲者收割计数（按收割核）。本核环上带标的闲者被就地收走的累计数。

### `kill_ckpt_counts() -> (usize, usize, usize)`
> sched | 当前任务延杀检查点的消费计数：`(系统调用返回边界, tick, 阻塞入口)`——tick 那一处在记账之后、片燃尽支之前。探针据此判带标者走的是哪条路。

### `kill_tick_at_expiry() -> u64`
> sched | tick 检查点开火那一刻当前任务的时间片恰好已经燃尽的次数（观测面）。自死不等片燃尽：探针的自标形 K3 先把片续成四倍再自标，单核靴里它死的那一拍若记在这里，就是自死被挪进了片燃尽支。

### `kill_stats_reset_kt()`
> sched | 延杀观测位清零（ktest 与探针起点取基线用；生产不调）。只在两核都没有在册待办时可用。

### `held_bits_kt() -> u8`
> sched | 本核此刻的结构锁持有位快照（ktest 口）：CURRENT 非空取它的 `held_locks` 结构位，CURRENT 为空取回落账本本核槽。钉「收割包络取放配平」。

### `steal_transit_empty_kt() -> bool`
> sched | 两核的偷取无归属窗槽是否都空（ktest 与探针口）。生产里槽只在 `try_steal_one` 的两段锁窗之间非零。

### `kill_kick_kt(cpu: usize)`
> sched | 向 `cpu` 发一发延杀踢（ktest 与探针口；生产口同一函数，参与门关时零动作）。

### `kill_mark_kt(t: *mut Task, code: i32) -> bool` `unsafe`
> sched | 直接给一枚手搭盒打延杀标记（ktest 口；生产写点是群杀的对核环一臂）。返真 = 首标成功；计数律同生产面。

### `kill_take_kt(t: *mut Task) -> Option<i32>` `unsafe`
> sched | 直接消费一枚盒上的标记、不经退出链（ktest 口），返首因码。

### `kill_harvest_kt(cpu: usize) -> bool` `unsafe`
> sched | 在环 `cpu` 上收割一枚带标闲者（ktest 与探针口——单核 ktest 手搭对核环、`-smp 2` 探针量副核自己的收割）。前提：IRQ 屏蔽、本核零结构锁、KL 不在身。

### `kill_mark_ring_kt(me: usize, pinned: usize, code: i32) -> usize` `unsafe`
> sched | 群杀对核环一臂的按核形（ktest 口）：`me` 以外的环上持 `pinned` 键的任务与对核偷取无归属窗里的那一枚只标记，返首标数。单核（参与门关）不发踢。

### `rq_link_kt(cpu: usize, t: *mut Task)` `unsafe`
> sched | 把一枚手搭盒挂到环 `cpu`（按 class 赋值面入环，家核写成 `cpu`；不发踢、不出选）。挂对核环只许给出选过滤得到的盒。

### `rq_unlink_kt_at(cpu: usize, t: *mut Task)` `unsafe`
> sched | 把一枚手搭盒摘出环 `cpu`（`rq_link_kt` 的配对清理；账本出账同经结构原语层）。

### `steal_transit_set_kt(cpu: usize, t: *mut Task)` `unsafe`
> sched | 直接写对核的偷取无归属窗槽（空指针 = 清；ktest 口——窗只存在对核的两段锁窗之间，单核造不出来）。

### `kill_flag_self_kt(code: i32) -> bool` `unsafe`
> sched | 探针口（`opt/berry/term` 的内核任务自标形）：当前任务给自己打延杀标记——造出「在 EL0 被对核标上」的同一状态，逐点钉三个消费点。

### `eligible_kt(my_cur: *mut Task, t: *const Task) -> bool`
> sched | 出选资格的按指针形（ktest 口；v1.26）——钉延杀位在出选律里的 sched 侧投影：带标者不出选，标记消费之后复原。

### `yield_park_arms() -> u64`
> sched | 让出落空而回 park 的累计次数（观测面；v1.26）——ktest 的 TERMY 直调让出臂收尾时它加一。双核探针靴里副核恒有别的可出选者，出选不落空，这个数在探针判决行里是证据（实测恒 0）。

### `yield_park_finalize_kt(prev: *mut Task)` `unsafe`
> sched | 让出臂收尾的直调形（ktest 口；v1.26）——回 Ready、归还让出片、记走证；TERMY 手搭「正在跑的让出者」调它。前提：IRQ 屏蔽、持本核 RQ 锁、`prev` 在本核环上。

### `wake_gate_clear(obj: usize) -> bool`
> sched | 观察面（ktest 对拍用）：唤醒门此刻对 `obj` 是否清空。读点契约同

### `set_namer(namer: Namer)`
> stuck | 注册等待对象命名器（内核 crate boot 期调用一次）。

### `set_enabled(on: bool)`
> stuck | 关/开本面。关 = 轮询早退零输出；再开从下一次轮询起效（已点过名的段不重点的去重环原样保留）。

### `enabled() -> bool`
> stuck | 本面是否开着。

### `probe_sleepers(now: u64, freq: u64, mut seen: Option<&mut balface::StuckSeen>) -> SleepProbe`
> stuck | 走查 SLEEPQ（`now`/`freq` = CNTVCT/CNTFRQ）。IRQ 屏蔽窗内调用；SQ 锁窗内只读字段并解析对象名。`seen` 给去重环时本段已点过名的不采（tick 路径）；给 `None` 时高龄者全采到帽为止（ktest 面）。超帽者计入 `aged` 不采。

### `ktest_poll_at(now: u64) -> (u32, usize, usize, u32)`
> stuck | ktest 专用，在夹具 SQ 窗内用私有实例跑一拍；返回报告数、去重数、待打行数和已打行数。crate 根别名为 `stuck_ktest_poll_at`。
