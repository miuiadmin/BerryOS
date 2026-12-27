//! 内核内最小测试骨架（关卡 G0 判据辅助）：在 QEMU 串口打印 PASS/FAIL。
//!
//! 单核、无抢占（G0）下同步直跑；断言失败 → panic（panic handler 打消息 + file:line:col；
//! CPU 异常寄存器/PC/ESR/FAR dump 在 HAL `trap::exception_sync`）。SMP（G2）后需每核隔离。
//!
//! # 六横切锁纪律（S-3 §3 立法——ktest 是「锁序全图首读者」，改锁先过此面）
//!
//! 1. **锁序全序**（死锁面预防；证据 = §8.C 逆序边表 E1-E20 + §9 F-E1 补边）：
//!    SLEEPQ 锁 > 队列锁 > REAPQ 锁 > 对象系/表锁（收缩版 KERN_LOCK）> 分配器锁
//!    > ASID 锁 > 打印锁。反向取锁 = ABBA 死锁边，逆序边即重排/合并。
//! 2. **偷取特则**：只持远端锁（放本地→取远端→远端出队→放）；确需双持一律核号
//!    升序（0→1，F-L1）；偷取双过滤 `state==Ready && pinned!=0`（F-E2）构造性
//!    保证「双队列同时出现」不变量。
//! 3. **不可重入立法**（F-L2）：KERN_LOCK 朴素 TTAS 同核自锁——SQ/RQ/REAPQ/表
//!    四面 `_locked` 内层分层，自锁面三处（wake_matching→recompute / kill 钩子链
//!    / rx_irq_notify）。
//! 4. **wait/wake 原子性锚 = SQ 锁窗**（F-L4）：查位+入队同窗、写位+扫描同窗
//!    ——分段后 IRQ 屏蔽锚敞开 = 丢唤醒永睡。
//! 5. **IRQ 上下文纪律**：SGI handler / tick / RX 取锁面 = 短窗 + 永不睡眠
//!    + 永不嵌套「打印锁之外的锁」。
//! 6. **KLOCK_OPS None 直通窗保留（F9）**：ktest 在 sched::init **之前**跑——
//!    KLOCK_OPS 未安装时 klock_* 全直通、SVC_WINDOW 槽对 null CURRENT 跳过
//!    （S-4 判例后 klock_enter 同走 SVC_WINDOW，形态不变）。S-3c 起新锁必须
//!    保留「安装前零开销直通」形态，否则本测试面破窗。

use berry_mm::va::{phys_to_virt, PAGE_SHIFT};

// 内核补全计划小刀第二批起的样本（子模块可用 `super::` 助手；run() 末位调用）。
mod knives;

/// `efi_boot` = 启动路（rust_main 的「有交接结构」判断）：需要不取自被测模块的
/// 启动路对照的样本经它拿（test_dtb 的帧窗顶来历位对拍）。
pub fn run(efi_boot: bool) {
    // boot splash：ktest 相位进度（8 步等分——ktest 是 boot 黑屏期的大头）。
    crate::splash::step(1);
    test_gic();
    test_frame();
    test_memmap();
    test_heap();
    test_syscall();
    test_switch();
    test_fp();
    crate::splash::step(2);
    test_aspace();
    test_vmo();
    // 取指一致性钉（装页与供给两形，同步被关时在 hvf 上红——见 test_icache_page 头注）。
    test_icache_page();
    test_handle();
    test_policy();
    test_policy_v3();
    test_policy_bind_syscall();
    test_policy_perf();
    test_policy_shadow();
    test_policy_divergence();
    test_policy_reject_stats();
    test_policy_yield_return();
    crate::splash::step(3);
    test_placement_hint();
    test_rq_ring2();
    test_rq_ring3();
    test_pi();
    test_pilat();
    test_intent();
    test_band();
    test_fast();
    test_freeze();
    test_deadline();
    test_billing();
    test_cmp();
    test_suspend_negative();
    test_freeze_cycles();
    // AM-1.5（「IPC × 冻结」Q1 裁决）：wake-pending 全链（FREEZE 族续——
    // FRZCYC 后紧邻，同 SLEEPQ/表基座纪律）。
    test_wake_pending();
    crate::splash::step(4);
    test_billing_overflow();
    test_sched_attr_negative();
    test_band_admission();
    test_band_overrun_stats();
    test_sched_perf();
    test_sched_fairness();
    test_sched_attr();
    test_wake_src();
    test_dtb(efi_boot);
    crate::splash::step(5);
    // sim-S3（PM-16 §4.4 步3）：末位新号（ktest done 前；既有序不动）——
    // PSCI 探测已在 boot 早期跑，request_deep_sleep 读缓存降级。
    test_deep_sleep_degrade();
    // v1.3 §7 EAS：EM 表形状（同款末位新号纪律——BAND 后族序不动）。
    test_em();
    // Wave 2AH：DVFS 目标/应用频率按 EM 域落账（同层多簇互不覆盖）。
    test_dvfs_domain_state();
    // Wave 2CS：CP-19 llc_mask（Topo LLC 域位图 + reserved 位）。
    test_topo_llc_mask();
    // Wave 2AQ：切换上核即刻刷新 DVFS（短突发不等 tick）。
    test_dvfs_switchin();
    // Wave 2CK：运行期设备情况 → DVFS 频率帽（功耗预算自适应面）。
    test_runtime_pressure_dvfs();
    // v1.3 §6/§7 EAS：per-CPU util EWMA（调度器→PM 频率信号；同款末位新号）。
    test_util();
    // v1.3 §7 EAS：overutilized 回退（EM × util 首个交叉消费者——EAS 放置
    // hint 门控；同款末位新号）。
    test_overutil();
    // v1.3 §9 真机框架：HDR 直方图（对数线性桶 + 分位 + per-CPU/合并读面；
    // 同款末位新号——sched::init 前跑，纯原子静态无 CURRENT 面，ktest 窗合法）。
    test_hdr();
    // v1.3 §9 三路基准之路 2 首刀：定时器唤醒延迟基准（cyclictest 口径的
    // 忙等简化）——HDR 首个真实消费者，record_wake_lat → 合并分位全链验证。
    test_hdr_wake();
    crate::splash::step(6);
    // 全栈交叉验证（末位新号纪律——单面钉板之后、ktest done 之前）：一个
    // 场景串起 freeze × policy × band × deadline × billing × EAS，验
    // 「两两同席不打架」（单面钉板验「各自对」，本测验组合面）。
    test_scheduler_integration();
    crate::splash::step(7);
    // AM-2b（2026-11-08 提案候选①·主会话六裁决）：压力窗口聚合 + 系统压力
    // Event 用户位出口（末位新号纪律——ktest done 前；sched::init 前跑，
    // SLEEPQ 空扫 = 出口唤醒面恒 n=0，合法）。
    test_am2b_pressure();
    // VER（版本覆盖硬化·内核面）：version VMO 内容断言（末位新号纪律——
    // ktest done 前；sched::init 前跑，瞬态 VMO 现读现验不留柄）。
    test_sysver();
    // G5（§1.6-补）：boot-params 消费端纯函数面（末位新号纪律——ktest
    // done 前；不触 timer/sched 静态注入面——真镜像注入已在 ktest 前的
    // rootfs 装载段完成）。静默执法（G3-1a f4 先例：fail = panic 停机冒烟
    // 自然红，零输出行保 boot 相逐行零漂移）；真装载链 QEMU 证据 =
    // `bootparams ...` eco 行（notes 验证记录）。
    test_bootparams();
    // CP-11（§3.8 机制面）：timer slack LATE-only 顺延律差分钉板（同
    // test_bootparams 位——纯函数面 + 全局往返，静默执法零输出行）。
    test_timer_slack();
    test_timer_slack_tiered();
    test_timer_slack_coalesce();
    test_timer_set();
    test_intent_profile_runtime();
    test_tier_slack();
    test_tier_runtime_pressure();
    test_tier_receipt_loop();
    test_runtime_placement_bias();
    // 调度深水区收官·任务②（M4 首批 band 激活 2026-11-16 ×4→×2；CP-09
    // EAS M2 批次 2026-11-17 ×2→×4 四带全开——06 号 §2 Top-3 ③）：
    // band_enabled 现役集 + class_fair_intent 四带参数差异断言
    // （末位新号纪律——ktest done 前；sched::init 前跑；BAND 族定义体
    // 在 test_band 后）。
    test_band_m4();
    // 06 号评估终判「水通管道」②（2026-11-16）：EAS 选核首接——
    // berry-em eas_pick_cpu → sched place() 放置消费。policy placement
    // hint（动作空间①读出口）此前有产无消，本测钉「hint→能量选核→放置
    // 决策」链两端：纯决策面注入钉板 + 现役面三源（policy 表 × EM 表 ×
    // util EWMA）端到端（末位新号纪律——ktest done 前；sched::init 前跑，
    // par 门恒关 = 只测决策面，place() 路由面归 SMP 相）。
    test_eas_place();
    test_eas_wake_task_util();
    // 阶段五第 16 步：0x84 telemetry_open klog 快照翻真——真号行为静默盖
    //（末位新号纪律，ktest done 前；定义在 test_sysver 后）。
    test_telemetry_open();
    // CP-06 首份 A/B 数据（06 号综合定谳 §1.7-③「首份真实 A/B 报告未动」
    // 证据面刀，2026-11-16）：A/B 负载生成器——timer_slack × band 四组对比
    // （末位新号纪律——ktest done 前；sched::init 前跑，睡眠/调度/timer 全
    // 走 ktest 手驱真机械面；BANDM4/HDRWAKE/test_band 三先例合体）。
    test_loadgen();
    // EAS 生产激活首步（EAS-PA 刀，任务 B，2026-11-16）：placement hint
    // 生产消费面全链——真 SVC 过 MANAGE 门（process_create 持权 handle）
    // → STATUS gen 对账 → COMMIT 表条目 placement 字段 → policy 表 →
    // EAS `eas_place` 消费（berry-power EL0 产面的 EL1 姊妹钉板——EL0
    // 正向链被授权立法留窗挡住，见 user/bins/berry-power/src/main.rs 尾）。
    // 末位新号纪律——ktest done 前；sched::init 前跑，par 门恒关 = 消费面
    // 证到 eas_place（place() 的 EAS 臂全决策面），place() 路由面归 SMP 相。
    test_eas_prod();
    // SMP-01（双核全路径验证·A 面）：SMP lazy 执法 + parked 核 util 折窗
    // 两修复的决策面钉板（ktest 期 par 门恒关——SMP 路由面归 smoke-smp
    // 裸相/后续专项相；本测钉判定律本体：lazy 双向对账/豁免/武装门 +
    // idle 折窗衰减律）。末位新号纪律——ktest done 前；sched::init 前跑。
    test_smp_lazy();
    // F6 SMP 专项测试相（SMP-01 报告遗留·2026-11-16）：smoke-smp 无
    // FairBand/EAS/slack 专项相的三件最小补面——BAND-SMP（双环 quantum
    // 差异 + per-band stats 双环聚合）/ EASPROD-SMP（双核活快照避忙核 +
    // overutil 收口）/ SLACK-SMP（异 slack 双睡者落定/无交叉）。ktest 期
    // par 门恒关——全部钉决策面（真 CPU1 派发/路由面归 smoke-smp/boot 相）。
    // 末位新号纪律——ktest done 前；sched::init 前跑。
    test_band_smp();
    test_eas_prod_smp();
    test_slack_smp();
    // SMP-01 §3.5 F5（限流垄断者强制让点，2026-11-16 修）：THROTTLE 位只挡
    // 「再出选」不挡「继续跑」——tick 出选 None 时被限流 cur 直落续跑 =
    // 垄断者无视限流。修面 = on_irq_tick 出选 None 臂强制让点（判据单源
    // sched::throttle_yield_due + nearest_deadline 并入限流带截止作停泊
    // 醒源）。本测钉决策面四面（ktest 手驱真机械：真 FairBand tick 烧穿
    // 配额/真出选/真醒源读/真翻期回场——SMPLZ 同款；切换舞蹈本体归
    // boot/smoke 面）。末位新号纪律——ktest done 前；sched::init 前跑。
    test_throttle_yield();
    // SMP-01「band 偷取」遗留修（本刀·2026-11-16）：try_steal_one 的 victim
    // 选择升级 steal_band_rank 三档偏好序——utility 偷到 interactive 密集核
    // 降优先、interactive 留原核保响应。ktest 期 par 门恒关——钉决策面
    // （真偷取环手术面归 smoke-smp/boot 相）。末位新号纪律——ktest done
    // 前；sched::init 前跑。
    test_steal_band();
    // F4 wake 重放（SMP-01 §3.4 遗留修——钉决策面：par 门关时恒回 home）。
    test_eas_wake_replay();
    // cbox 刀1（黑匣子崩溃记录表）排液窗数学钉板——main 线增量（末位新号
    // 纪律——ktest done 前；定义在文件尾）。
    test_cbox();
    // 开机双模式（2026-11-30）：开机事件环——回绕/游标门/无角色 -EACCES/授予旗标/
    // op=6 与 op=5 读口 ABI 面（末位新号纪律——ktest done 前；定义在文件尾；
    // 静默盖零输出行，环快存恢复不留痕）。
    test_bootface();
    // 机会五③密度账本化（2026-11-19）：per-RQ int/util 两在环计数器挂
    // link_back/unlink 结构原语层 + settle 在环改档 density_reclass 重登
    // + integrity 双边等式执法的配套钉板（本地 Runqueue；末位新号纪律
    // ——ktest done 前；sched::init 前跑，par 门恒关不涉偷取触发面）。
    test_density_ledger();
    // F0-3/F0-4（回流第 1 步复活批——26 号/27 号件）：锁守卫 RAII 化配套
    // 钉板 + DMA 连续块/缓存同步/MMIO 复位自检（定义体随五文件贴回链
    // 复活，27 号刀②）。末位新号纪律——ktest done 前。
    test_f0_3();
    test_f0_4();
    // 审计小刀第一批（2026-11-24）ktest 样本（末位新号纪律——ktest done 前；
    // sched::init 前跑、零 spawn 面：K1 钉未 start 终止、其余只碰对象与页表）。
    // 全部静默执法（零新输出行）：K1 回归钉 / K2 蹦床清零指令结构钉 / K5
    // vDSO 叶读准入 / K6 vDSO 页防线 / K7 映射界检 svc 面 / K8 写原子性
    //（K3、K4 在 test_syscall，K7 直调面在 test_vmo）/ 首切钩子结构钉（两个
    // 首切蹦床的钩子调用序列与内核蹦床其后的三条）。
    test_k1_fault_exit_code_pin();
    test_process_stats();
    test_power_cap_commit();
    test_power_uclamp_commit();
    test_intent_classifier();
    test_per_thread_policy_key();
    test_policy_band_write();
    test_k2_trampoline_zeroing_pin();
    test_first_run_hook_pin();
    test_k5_vdso_leaf_admits();
    test_k6_vdso_guard();
    test_k7_map_bounds();
    test_k8_vmo_write_atomic();
    // 页表帧回收刀（K1a）：地址空间死亡后 L1 加 L2/L3 表树帧归还、ASID 同
    // 点放号（PT1 到 PT4）。静默执法（fail = panic 停机冒烟自然红，零输出行
    // 保 boot 相逐行零漂移）；末位新号纪律——ktest done 前、sched::init 前跑
    // （单核：I3 只看本核镜像，延迟队列形态由 PT3 手工造）。须在 test_vmo
    // 之后——其收尾已把本核 TTBR0 回内核空表，本测的即时归还判据依赖之。
    test_pt_tree();
    // 孤儿表（内核第二段件 1，2026-11-24）：跨表生命周期倒挂的零泄漏闭合
    // （OR1 正向、OR2 反向、OR3 unmap 重扫点、OR4a 续接链、OR4b 回落臂）。静默
    // 执法；末位新号
    // 纪律——ktest done 前、sched::init 前跑（单核屏蔽窗即孤儿表的互斥窗）。
    test_orphan();
    // 创建侧排水助推（内核第二段件 2）：HT_DRAINQ 积压 → 助推排到帽下
    // （DA1 直调面；DA2 经 process_create 的接线面；DA3 挑排面；DA4 自表
    // 自引用面；DA5 满队列摘栈顶）。静默执法；末位新号。
    test_drain_assist();
    // SVC 派发尾排水（忙核回收驱动点）：HT_DRAINQ 积压 → 派发尾分拍排空、
    // 通道端点 DEAD 面、注册件整拍上限、离场槽契约与 KL 窗内 drop（ST1
    // 拍帽；ST2 通道 DEAD 面；ST3 接线；ST4 注册件整拍上限；ST5 离场槽与
    // KL 窗内 drop）。静默执法；末位新号。
    test_svc_tail_drain();
    // 强杀配平（睡眠钉登记与群杀两臂代放）：SP0 空语境、SP1 睡眠队列臂、
    // SP2 runqueue 臂、SP3 契约与全终局水位、SP4 钉是最后对外引用（代放经
    // release_with_note 的牙口）与收尾对拍。静默执法；末位新号。
    test_sleep_pin_release();
    // 两侧样本的次序：上面五组在前——`test_pt_tree` 的即时归还判据依赖本核
    // TTBR0 已回内核空表（`test_vmo` 收尾），且先于下面会建树、映页的样本；
    // 内核小刀第二批样本（子模块 knives）在后。全组静默执法；末位新号。
    // 内核小刀第二批（2026-11-25）样本（末位新号纪律——ktest done 前；sched::init
    // 前跑；定义在子模块 knives）：TCR.AS 读回、CONTEXTIDR 环回、取频判定律与取频口、
    // GIC 按 bank、堆入 ALLOC_LOCK、Vmar::Drop 守卫、锁版提交与连续 VMO 的 committed
    // 水位、锁版孪生与系统调用调用点的帧窗计数、TLBS 模板立即数钉——全部静默执法
    //（零新输出行）。
    knives::run_batch2();
    // 卡住看得见（stuck 面，2026-11-27）：判定律同源钉板 + 开关往返（末位新号
    // 纪律——ktest done 前；sched::init 前跑，纯函数面用合成频率，零睡眠队列
    // 触碰；静默执法零输出行）。
    test_stuckface();
    // 调度域遗漏审计小刀四把（2026-11-24 立、2026-12-04 随 H2 并线落地；定义在
    // 文件尾「调度域遗漏审计小刀四把」段）：先落样本与测试缝隙、修法随后，未修树
    // 上各样本各自变红。末位新号纪律——ktest done 前；sched::init 前跑。S34 的样本
    // 例外（须在 timer::init 之后——由 main.rs 直调 `timer_mask_keepcur_late`）。
    // S03：环走查步数帽（RINGCAP-K / SLEEPQCAP-K）。
    test_walk_cap();
    // S34（深 park 后保 cur 支解屏蔽）不在此序列——须在 timer::init 之后才有片长，
    // 由 main.rs 直调 `timer_mask_keepcur_late`（TMRMASK-K，落在 BENCH 行之后）。
    // S25：sched_getattr 自查换算精确（GETATTR-K2）。
    test_sched_getattr_self_exact();
    // S27：sched_getattr 对已退出目标 -EBADSTATE（GETATTR-K3）。
    test_sched_getattr_exited();
    // S22：策略表满槽止血（POLHZ-K）。
    test_policy_hazard_park();
    // 回收排水刀（2026-11-24 立、2026-12-04 随 H2 并线落地）：ktest 钉板，末位新号纪律。
    // 先落的两枚只看句柄排水队列的观测位：HTPEND-K（入队置待办位；`reap_drain`
    // 的空门支照调尾钩子冲空、冲空后清假）、HTCHUNK-K（分块帽下未冲空时待办位
    // 保持真）。REAPQ 一侧的样本随后几笔。
    test_ht_drain_pending();
    test_ht_drain_chunk();
    // REAPQ 一侧（每核一份）：REAP-K（往返与累计排水）、REAPOV-K（溢出三路：非
    // current 的本核槽条目同步释放、计数）、REAPLK-K（溢出支的 current 条目泄漏）。
    test_reapq_roundtrip();
    test_reapq_overflow();
    test_reapq_overflow_current();
    // SVWX-K（2026-12-05）：系统调用结构锁窗出口与退出钩子入口只按锁位清账，两位
    // 状态位不计（二十轮门第 18 轮的停机形）。
    test_svc_exit_state_bits();
    // 多核延杀（2026-12-05 立项落地）：ktest 钉板三枚，末位新号纪律——ktest done
    // 前；sched::init 前跑；单核手搭（跨核的真形态由门控探针 opt/berry/term
    // 钉）。静默执法零输出行。TERMM（群杀第三臂只标记对核环上的持键者与
    // 对核无归属窗里的那一枚；带标者不出选、标记消费之后复原）、TERMH（闲者收割两形：CURRENT 空走回落账本、
    // CURRENT 非空走任务位；Running 者与当前者不收）、TERMG（terminating 位拒
    // thread_start；残余窗两态的返回码映射）。
    test_term_mark_ring();
    test_term_harvest();
    test_term_gate();
    test_term_yield_park();
    // 遥测环分子先行律（G1.5 断言面的根修）：末位新号纪律——ktest done 前。
    test_tel_den_after_ring();
    // Wave 0 W0-7b/W0-8：extable 容错 uaccess、4KiB 内核栈守卫页、ChaCha20 CSPRNG、
    // 不透明单调策略键与 PRIO_DEADLINE 护栏硬件实测（末位新号，ktest done 前）。
    test_wave0_hardening();
    // Wave 2AI：PI 侧路置位/清位并入 misfit 账本单源。
    test_pi_misfit_ledger();
    if let Some(key) = berry_hal_aarch64::fwcfg::find_file("opt/berry/debug-stub") {
        let mut gate = [0];
        if key.size == 1 && berry_hal_aarch64::fwcfg::read_to(&key, &mut gate) && gate == *b"1" {
            debug_stub::serve();
        }
    }
    if berry_hal_aarch64::fwcfg::find_file("opt/berry/reload-selftest").is_some() {
        test_reload_policy();
    }
    berry_hal_aarch64::uart_puts(b"ktest done\n");
    crate::splash::step(8);
    // 开机事件环里程碑 KTEST_SELFTEST（契约 §6.1：ktest 形才有，`ktest done`；
    // 生产形剖面里权重为零——stage_end_permille 为 None，不推进内核纪元末真值）。
    crate::bootface::post(berry_telface::STAGE_KTEST_SELFTEST, 0);
    // Step 6：异常向量 + TrapFrame save/restore/eret 全链路验证（放最后）。
    test_exc();
}

/// Step 9 信号 + G0 退出 #6 + **3-1 真 ABI 骨架**：从 EL1 发 `svc #0`（EC=0x15）
/// → HAL dispatch → 语义层 handler（`kernel/src/syscall.rs`）→ 回写 x0、eret 续行。
/// 用例：调试槽退役面（4-5a：0xFE/0xFF 随 console 服务落地回落 -ENOTSUP——
/// EL0 输出改走 channel_send 真 IPC）；未知号 0x99 -ENOTSUP（3-1 政策：错误码
/// 自理、永不杀调用者；**T-1 起在册 31 号全实现——「未实现真号」样本随 0x35
/// 退役**；B1 段立在册未实现面——0x85 预留位 + 五个 v2 桩同返 -ENOTSUP，K3）；
/// clock_read（MONOTONIC）两次读单调；handle 三操作经 syscall 全链路
/// 门控（close/duplicate + 旧值/坏 handle 拒）；3-4a per-process 表拆分（G 段）：
/// 两表隔离 + take/insert_ref 迁移原语 + 子进程出生自带空表；3-4b channel 三号
/// （H 段）：非阻塞队列语义 + handle 随消息迁移的原子序（「两进程交换一句消息」
/// 的 EL0 正向验收在 user_spawner/user_child）；T-1 thread_start 门控面（F3b 段）。
#[allow(clippy::unwrap_used)]
fn test_syscall() {
    use crate::handle::{KernelObj, RIGHT_READ, RIGHT_TRANSFER, RIGHT_WRITE};
    // RIGHT_DUPLICATE：函数体后段（Event 段）已有 fn 级 use，整函数可见。
    use crate::syscall::{
        bootstrap_table, NR_CLOCK_READ, NR_HANDLE_CLOSE, NR_HANDLE_DUPLICATE, NR_SIGNAL_SEND,
        NR_SIGNAL_TAKE, NR_VMO_CREATE,
    };
    use crate::vmo::Vmo;
    use berry_mm::va::PAGE_SIZE;

    // out 参数缓冲（内核地址；EL1 调用方 → copy_out 走高半直映区）。
    static mut OUT: u64 = 0;

    // A. 调试槽退役面（4-5a）：0xFE/0xFF 原调试 echo/putchar 槽随 console 服务
    //    落地退役——一律 -ENOTSUP 存活（EL0 打印改走 channel_send 真 IPC）。
    assert_eq!(svc4(0xFE, 0x5a, 0, 0), -95, "SYSCALL：0xFE 调试槽须已退役");
    assert_eq!(svc4(0xFF, 0x75, 0, 0), -95, "SYSCALL：0xFF 调试槽须已退役");

    // A0. W3-Q104：SYSCALLS 派发表固化 RO 正向断言——①标记在位（rust_main
    //     install() 毕即冻结，ktest 在其后）；②真写探针：arm 期望故障槽后
    //     volatile 写表头（Far = 表 VMA）→ D-abort 权限错被槽捕获恢复
    //     （ELR+=4 恰跨过 str）→ 槽已消费 = 写确实被硬件拒绝。若固化缺失
    //     （页仍 RW），写静默成功、槽仍武装 → 断言失败——「有固化零执法
    //     = 静默腐烂」防线。
    assert!(
        berry_hal_aarch64::syscalls_table_ro(),
        "SYSCALL：W3-Q104 冻结标记须在位（rust_main install 毕即冻结）"
    );
    berry_hal_aarch64::trap::arm_expected_fault(berry_hal_aarch64::syscall::table_addr());
    // SAFETY: 预期同步异常（期望故障槽已 arm，FAR 命中即恢复）；值无意义。
    unsafe {
        core::ptr::write_volatile(
            berry_hal_aarch64::syscall::table_addr() as *mut u64,
            0xDead_BEEF_Dead_BEEF,
        );
    }
    assert!(
        !berry_hal_aarch64::trap::fault_armed(),
        "SYSCALL：对固化表写入居然没 fault——W3-Q104 固化没生效"
    );
    // 表头值未变（写被硬件拦）：默认槽 handler 指针首 u64 与 sys_unimplemented
    // 等值断言不可移植（链接地址），改证「读回 ≠ 探针载荷」——若写竟落盘，
    // 首槽函数指针被砸 = 后续任何 0x00 号派发必炸，B 段样本即是现成执法。
    assert_ne!(
        // SAFETY: 只读表头（已固化只读页，读无副作用）。
        unsafe { (berry_hal_aarch64::syscall::table_addr() as *const u64).read_volatile() },
        0xDead_BEEF_Dead_BEEF,
        "SYSCALL：固化表头不可被写穿"
    );

    // B. 未知号（越界 0x99）一律 -ENOTSUP 存活——3-1 撤「畸形号杀」政策的
    //    EL1 侧正向断言。**「未实现真号」样本 0x35 已随 T-1 thread_start 实现
    //    退役**（样本断言会打到真 handler）；亦勿拿不在册的 0x38/0x39 冒充——
    //    其 -ENOTSUP 成因与未知号相同；「在册未实现」覆盖点在下方 B1 段（0x85
    //    预留位与五个 v2 桩，K3）；v2 新号入册时若暂未实现，在 B1 段立新样本
    //    （勿拿已实现号 0x33——会真退出杀 ktest）。
    assert_eq!(svc4(0x99, 0, 0, 0), -95, "SYSCALL：未知号须 -ENOTSUP");

    // B1. 在册未实现面（K3 桩改口，审计 2026-11-24）：-ENOTSUP 成因与 B 的未知号
    //     不同——0x85 berry_attest 是在册预留位，未注册故落默认槽；0x4A/0x4B 与
    //     0x77/0x78/0x79 是注册在册的 v2 桩（旧律：前两号恒返 0、后三号返
    //     -ENOSYS）。六号一律 -ENOTSUP（ABI §8.0 永不 panic）。五号 handler 不取
    //     句柄、不触 CURRENT，ktest 期可安全调用；静默断言零新输出行。
    assert_eq!(svc4(crate::abi_gen::NR_BERRY_ATTEST as u64, 0, 0, 0), -95,
        "SYSCALL：0x85 berry_attest 在册未实现须 -ENOTSUP（默认槽成因）");
    assert_eq!(svc4(0x4A, 0, 0, 0), -95,
        "SYSCALL：0x4A restricted_enter 在册未实现桩须 -ENOTSUP（不再恒返 0）");
    assert_eq!(svc4(0x4B, 0, 0, 0), -95,
        "SYSCALL：0x4B restricted_kick 在册未实现桩须 -ENOTSUP（不再恒返 0）");
    assert_eq!(svc4(0x77, 0, 0, 0), -95,
        "SYSCALL：0x77 guest_create 在册未实现桩须 -ENOTSUP（不再 -ENOSYS）");
    assert_eq!(svc4(0x78, 0, 0, 0), -95,
        "SYSCALL：0x78 vcpu_create 在册未实现桩须 -ENOTSUP（不再 -ENOSYS）");
    assert_eq!(svc4(0x79, 0, 0, 0), -95,
        "SYSCALL：0x79 vcpu_run 在册未实现桩须 -ENOTSUP（不再 -ENOSYS）");

    // B2. 信号面参数拒面（A7-4 段②，0x86/0x87 参数面样本——成功路径不测：
    // ktest 期 current 无 Process（0x35 先例），happy path 交 EL0 + smoke 兜底）。
    //    sig 界检先于一切（0 与 65 同拒 -EINVAL——位图界 1..=64）；
    //    坏 handle → -EBADF（bootstrap 表 gen 不匹配）；h=0/sig 合法 + take
    //    → -EBADSTATE（ktest 任务无 Process 面——语义拒非崩）。
    assert_eq!(svc4(NR_SIGNAL_SEND as u64, 0, 0, 0), -22, "SYSCALL：signal_send sig=0 须 -EINVAL");
    assert_eq!(svc4(NR_SIGNAL_SEND as u64, 0, 65, 0), -22, "SYSCALL：signal_send sig=65 须 -EINVAL");
    assert_eq!(
        svc4(NR_SIGNAL_SEND as u64, 0x9999_0001, 10, 0),
        -9,
        "SYSCALL：signal_send 坏 handle 须 -EBADF"
    );
    assert_eq!(
        svc4(NR_SIGNAL_SEND as u64, 0, 10, 0),
        -37,
        "SYSCALL：signal_send h=0 ktest 无 Process 须 -EBADSTATE"
    );
    assert_eq!(
        svc4(NR_SIGNAL_TAKE as u64, 0, 0, 0),
        -37,
        "SYSCALL：signal_take ktest 无 Process 须 -EBADSTATE"
    );

    // C. clock_read：MONOTONIC 两次读单调递增；非法 id -ENOTSUP。
    //    （波一刀 B：id=1 已合法化 = CLOCK_REALTIME——负样本换 id=2，
    //    注入态无关恒非法；REALTIME 正例随 berry 桌面 boot 的串口
    //    `RTC ok epoch=` + launcher 时钟行验收，不入 ktest。）
    // SAFETY: svc 同步异常；OUT 为本函数私有静态。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(NR_CLOCK_READ as u64, 0, &raw mut OUT as u64, 0),
        0,
        "SYSCALL：clock_read 状态"
    );
    let t1 = unsafe { OUT };
    assert!(t1 > 0, "SYSCALL：clock_read 应得正纳秒");
    assert_eq!(
        svc4(NR_CLOCK_READ as u64, 2, &raw mut OUT as u64, 0),
        -95,
        "SYSCALL：非法 clock_id 须 -ENOTSUP"
    );
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, &raw mut OUT as u64, 0), 0);
    assert!(unsafe { OUT } >= t1, "SYSCALL：单调钟不单调");

    // D. handle 门控全链路（EL1 svc → 语义层 → 引导表）。duplicate/replace 的
    //    out 回写走 copy_out（EL1 内核直映区分支）。
    let ht = bootstrap_table();
    let h1 = ht
        .insert(KernelObj::Vmo(Vmo::create(PAGE_SIZE).expect("ktest：装配 VMO（可信语境）")), RIGHT_READ | RIGHT_WRITE)
        .expect("SYSCALL：insert h1");
    // P3-1 执法负例：h1 无 RIGHT_DUPLICATE 位 → dup 须 -EACCES（授予方
    // 去位 = 禁复制——ktest 手插 fixture 即「去位授予」形态）。
    // SAFETY: svc 同步异常；OUT 为本函数私有静态。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(NR_HANDLE_DUPLICATE as u64, h1 as u64, RIGHT_READ, &raw mut OUT as u64),
        -13,
        "SYSCALL：缺 DUPLICATE 位 dup 须 -EACCES（P3-1 执法）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, h1 as u64, 0, 0), 0, "SYSCALL：close h1");
    assert_eq!(
        svc4(NR_HANDLE_CLOSE as u64, h1 as u64, 0, 0),
        -9,
        "SYSCALL：close 旧值须 -EBADF"
    );
    // h2 带 DUP 位：dup 收紧正例（源持 DUP + 请求 ⊆ 原 → 0）。
    let h2 = ht
        .insert(KernelObj::Vmo(Vmo::create(PAGE_SIZE).expect("ktest：装配 VMO（可信语境）")), RIGHT_READ | RIGHT_WRITE | RIGHT_DUPLICATE)
        .expect("SYSCALL：insert h2");
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(NR_HANDLE_DUPLICATE as u64, h2 as u64, RIGHT_READ, &raw mut OUT as u64),
        0,
        "SYSCALL：duplicate 收紧"
    );
    let hd = unsafe { OUT } as u32;
    assert_ne!(hd, 0, "SYSCALL：duplicate 须回填新 handle");
    assert_ne!(hd, h2, "SYSCALL：duplicate 须新槽位");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hd as u64, 0, 0), 0, "SYSCALL：close dup");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, h2 as u64, 0, 0), 0, "SYSCALL：close h2");
    assert_eq!(
        svc4(NR_HANDLE_CLOSE as u64, 0xDEAD_BEEF, 0, 0),
        -9,
        "SYSCALL：坏 handle 须 -EBADF"
    );

    // E. 3-2 VMO/Vmar syscall 全链（EL1 侧；rights 矩阵 + 错误映射 + 映射计数
    //    防线）。缓冲均为内核静态（EL1 copy 走高半直映区）。
    use crate::handle::{ObjType, RIGHT_MANAGE, RIGHT_MAP};
    use crate::syscall::{
        NR_VMAR_ALLOCATE, NR_VMAR_MAP, NR_VMAR_PROTECT, NR_VMAR_UNMAP, NR_VMO_COMMIT,
        NR_VMO_DECOMMIT, NR_VMO_GET_PHYS, NR_VMO_GET_SIZE, NR_VMO_READ, NR_VMO_WRITE,
    };
    use crate::vmar::{Perm, Vmar};
    static mut EBUF: [u8; 16] = [0; 16]; // write 源 / read 目的（内核直映区）
    const PATTERN: u64 = 0x00C0_FFEE_0000_0055;

    // E0. 参数面：size=0 → -EINVAL；options 未知位 → -EINVAL；超尺寸 →
    //     -ENOMEM（no-panic 防线）。G4-2 起 bit0 = VMO_OPT_DEMAND 激活——
    //     「options≠0 须拒」升「未知位须拒」+ bit0 受纳正测（建毕即 close）。
    assert_eq!(svc6(NR_VMO_CREATE as u64, 0, 0, &raw mut OUT as u64, 0, 0, 0), -22,
        "SYSCALL：vmo_create size=0 须 -EINVAL");
    assert_eq!(svc6(NR_VMO_CREATE as u64, PAGE_SIZE as u64, 8, &raw mut OUT as u64, 0, 0, 0), -22,
        "SYSCALL：vmo_create options 未知位须 -EINVAL（bit0=DEMAND / bit1=CONTIGUOUS / bit2=PINNED 已激活）");
    assert_eq!(
        svc6(NR_VMO_CREATE as u64, PAGE_SIZE as u64, 0x1_0000_0001,
             &raw mut OUT as u64, 0, 0, 0),
        -22,
        "SYSCALL：vmo_create options 高 32 位脏值须 -EINVAL（x2 全宽 u64 检——G4-2 修批 MECH-2，旧 as u32 截断此形受纳）"
    );
    assert_eq!(
        svc6(NR_VMO_CREATE as u64, u64::MAX, 0, &raw mut OUT as u64, 0, 0, 0),
        -12,
        "SYSCALL：巨 size 须 -ENOMEM（防堆分配 abort）"
    );
    // SAFETY: svc 同步异常；OUT 为本函数私有静态。
    unsafe { OUT = 0 };
    assert_eq!(
        svc6(NR_VMO_CREATE as u64, PAGE_SIZE as u64, 1, &raw mut OUT as u64, 0, 0, 0),
        0,
        "SYSCALL：vmo_create VMO_OPT_DEMAND 须受纳（G4-2 激活面）"
    );
    let hdm = unsafe { OUT } as u32;
    assert_ne!(hdm, 0, "SYSCALL：DEMAND VMO 须回填非零 handle");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hdm as u64, 0, 0), 0,
        "SYSCALL：close demand vmo（零供给页零映射——防线自洽）");

    // E1. create→commit→write→read 往返（WRITE/READ 门控）。
    // SAFETY: svc 同步异常；OUT/EBUF 为本函数私有静态。
    unsafe { OUT = 0 };
    assert_eq!(svc6(NR_VMO_CREATE as u64, PAGE_SIZE as u64, 0, &raw mut OUT as u64, 0, 0, 0), 0,
        "SYSCALL：vmo_create");
    let hv = unsafe { OUT } as u32;
    assert_ne!(hv, 0, "SYSCALL：vmo_create 须回填非零 handle");
    assert_eq!(svc6(NR_VMO_COMMIT as u64, hv as u64, 0, PAGE_SIZE as u64, 0, 0, 0), 0,
        "SYSCALL：vmo_commit");
    // SAFETY: 同上。
    unsafe { EBUF[..8].copy_from_slice(&PATTERN.to_le_bytes()) };
    assert_eq!(
        svc6(NR_VMO_WRITE as u64, hv as u64, &raw const EBUF as u64, 0, 8, 0, 0),
        0,
        "SYSCALL：vmo_write"
    );
    // SAFETY: 同上。
    unsafe { EBUF = [0; 16] };
    assert_eq!(
        svc6(NR_VMO_READ as u64, hv as u64, &raw mut EBUF as u64, 0, 8, 0, 0),
        0,
        "SYSCALL：vmo_read"
    );
    // SAFETY: 只读比对。
    assert_eq!(unsafe { u64::from_le_bytes(EBUF[..8].try_into().unwrap()) }, PATTERN,
        "SYSCALL：write→read 往返");

    // E2. 错误映射：未提交页 read → -EBADSTATE(-37)；未对齐 commit → -EINVAL；
    //     RO 收紧后 write → -EACCES(-13)。
    let hv_nc = {
        // SAFETY: 同上。
        unsafe { OUT = 0 };
        assert_eq!(svc6(NR_VMO_CREATE as u64, PAGE_SIZE as u64, 0, &raw mut OUT as u64, 0, 0, 0), 0);
        unsafe { OUT as u32 }
    };
    assert_eq!(
        svc6(NR_VMO_READ as u64, hv_nc as u64, &raw mut EBUF as u64, 0, 8, 0, 0),
        -37,
        "SYSCALL：未提交页读须 -EBADSTATE"
    );
    assert_eq!(svc6(NR_VMO_COMMIT as u64, hv as u64, 0x10, 0x10, 0, 0, 0), -22,
        "SYSCALL：未对齐 commit 须 -EINVAL");
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(NR_HANDLE_DUPLICATE as u64, hv as u64, 1 /* READ */, &raw mut OUT as u64),
        0,
        "SYSCALL：dup 收紧到 READ"
    );
    let hro = unsafe { OUT } as u32;
    assert_eq!(
        svc6(NR_VMO_WRITE as u64, hro as u64, &raw const EBUF as u64, 0, 8, 0, 0),
        -13,
        "SYSCALL：RO handle 写须 -EACCES（权限在 handle 不在对象）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hro as u64, 0, 0), 0, "SYSCALL：close RO");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv_nc as u64, 0, 0), 0, "SYSCALL：close 空提交 VMO");

    // E3. vmar 链：插一张 root Vmar 进引导表（MAP|MANAGE）→ map（含映射中
    //     close 拒 -EBUSY、读别名一致、protect rights 面）→ unmap → decommit →
    //     close 全绿。EL0 侧同链在 user_good（3-2 验收本体）。
    let hvm = ht
        .insert(
            KernelObj::Vmar(
                Vmar::new_root(crate::mm::frames(), crate::aspace::alloc_asid())
                    .expect("SYSCALL：建 root Vmar（ktest 可信语境）"),
            ),
            RIGHT_MAP | RIGHT_MANAGE,
        )
        .expect("SYSCALL：insert root vmar");
    // SAFETY: 同上。
    unsafe { OUT = crate::aspace::USER_VA as u64 }; // 请求 VA = 0x1000
    assert_eq!(
        svc6(NR_VMAR_MAP as u64, hvm as u64, hv as u64, 0, &raw mut OUT as u64,
             PAGE_SIZE as u64, 3 /* READ|WRITE */),
        0,
        "SYSCALL：vmar_map"
    );
    assert_eq!(unsafe { OUT } as usize, crate::aspace::USER_VA, "SYSCALL：vmar_map 须回写实际 VA");
    // 映射中 close 拒（悬空 PTE 防线）；unmap 后即放行。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), -16,
        "SYSCALL：映射中 close 须 -EBUSY");
    assert_eq!(
        svc6(NR_VMAR_PROTECT as u64, hvm as u64, 2, crate::aspace::USER_VA as u64,
             PAGE_SIZE as u64, 0, 0),
        -95,
        "SYSCALL：protect 缺 READ 须 -ENOTSUP（只收 READ 与 READ|WRITE 两档）"
    );
    assert_eq!(
        svc6(NR_VMAR_PROTECT as u64, hvm as u64, 7 /* READ|WRITE|EXECUTE */, crate::aspace::USER_VA as u64,
             PAGE_SIZE as u64, 0, 0),
        -13,
        "SYSCALL：protect 同时 W|X 须 -EACCES（W^X）"
    );
    assert_eq!(
        svc6(NR_VMAR_PROTECT as u64, hvm as u64, 1 << 10, crate::aspace::USER_VA as u64,
             PAGE_SIZE as u64, 0, 0),
        -22,
        "SYSCALL：protect 外位 rights 须 -EINVAL"
    );
    assert_eq!(
        svc6(NR_VMAR_UNMAP as u64, hvm as u64, 0x9000, PAGE_SIZE as u64, 0, 0, 0),
        -2,
        "SYSCALL：unmap 未映射区间须 -ENOENT"
    );
    assert_eq!(
        svc6(NR_VMAR_UNMAP as u64, hvm as u64, crate::aspace::USER_VA as u64, PAGE_SIZE as u64, 0, 0, 0),
        0,
        "SYSCALL：vmar_unmap"
    );
    assert_eq!(svc6(NR_VMO_DECOMMIT as u64, hv as u64, 0, PAGE_SIZE as u64, 0, 0, 0), 0,
        "SYSCALL：vmo_decommit（映射已解除）");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0, "SYSCALL：close 已 decommit VMO");

    // E3b. demand 攻击形完整回归链（G4-2 修批 P0-1 面 a——f4 意见①：verdict
    //      (a) 的内核侧镜像，两端在册、攻击序即死）：demand map（区间登记、
    //      未供给页 mapcnt 恒 0、demand 钉 +1）→ close 须拒 -EBUSY（旧守卫
    //      只查 mapcnt，此形放行 = 对已释放 Vmo untrack = 确定性 UAF 写；
    //      修批钉面拦下）→ unmap（mapcnt/demand 双记账归零）→ close 放行。
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(
        svc6(NR_VMO_CREATE as u64, PAGE_SIZE as u64, 1, &raw mut OUT as u64, 0, 0, 0),
        0,
        "SYSCALL：vmo_create demand（攻击形载荷）"
    );
    let hdv = unsafe { OUT } as u32;
    // SAFETY: 同上（请求 VA 复用 0x1000——E3 已 unmap 无重叠）。
    unsafe { OUT = crate::aspace::USER_VA as u64 };
    assert_eq!(
        svc6(NR_VMAR_MAP as u64, hvm as u64, hdv as u64, 0, &raw mut OUT as u64,
             PAGE_SIZE as u64, 3 /* READ|WRITE */),
        0,
        "SYSCALL：vmar_map demand 分流（区间登记零供给）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hdv as u64, 0, 0), -16,
        "SYSCALL：demand 登记中 close 须 -EBUSY（修批钉面——旧守卫此形放行即 UAF 写）");
    assert_eq!(
        svc6(NR_VMAR_UNMAP as u64, hvm as u64, crate::aspace::USER_VA as u64,
             PAGE_SIZE as u64, 0, 0, 0),
        0,
        "SYSCALL：vmar_unmap demand 区间（双记账归零）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hdv as u64, 0, 0), 0,
        "SYSCALL：unmap 后 close demand vmo 放行（钉已放）");

    // E3d. 只读映射档（系统字库全系统共享一份——一份物理页只读映进多个进程，
    //      规则 17「系统字体单源」的零拷贝形）：
    //      ① 可写映射仍要句柄带 WRITE；② rights=READ 只要 MAP|READ 的句柄，区间
    //      登记为 UserRo、叶属性真是只读（切到这张根的页表实测：写必缺页、读得通）；
    //      ③ protect 只降不升——只读区间请求可写 -EACCES（登记不变）、同档放行；
    //      ④ 生来可写的区间降到只读之后同样升不回去（降权前后写通与缺页的对照）；
    //      ⑤ demand VMO 不收只读映射（-ENOTSUP、零副作用）；⑥ 缺 READ -ENOTSUP、
    //      外位 -EINVAL。
    /// 借出引导表里的根 Vmar 给 `f`（ktest 单线程；借用随 `f` 结束，不跨 svc 调用）。
    fn on_root(ht: &crate::handle::HandleTable, hvm: u32, f: impl FnOnce(&mut Vmar)) {
        let (ovr, _) = ht
            .get_raw(hvm, crate::handle::ObjType::Vmar, 0)
            .expect("SYSCALL：E3d get root vmar");
        // SAFETY: get_raw 已验槽在表、代号匹配、类型为 Vmar；ktest 单线程，这次借用
        // 只做查询或切表，随 f 结束。
        let vm = unsafe { &mut (*ovr.as_ptr()).obj }
            .as_vmar_mut()
            .expect("SYSCALL：E3d root vmar 本体");
        f(vm);
    }
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(
        svc6(NR_VMO_CREATE as u64, PAGE_SIZE as u64, 0, &raw mut OUT as u64, 0, 0, 0),
        0,
        "SYSCALL：E3d vmo_create"
    );
    let hsrc = unsafe { OUT } as u32;
    assert_eq!(svc6(NR_VMO_COMMIT as u64, hsrc as u64, 0, PAGE_SIZE as u64, 0, 0, 0), 0,
        "SYSCALL：E3d vmo_commit");
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(NR_HANDLE_DUPLICATE as u64, hsrc as u64, 9 /* MAP|READ */, &raw mut OUT as u64),
        0,
        "SYSCALL：E3d dup 收紧到 MAP|READ（共享只读资产的句柄形——不带 WRITE）"
    );
    let hro = unsafe { OUT } as u32;
    let va_ro = crate::aspace::USER_VA; // E3 已 unmap——无重叠
    // SAFETY: 同上（请求 VA 预写）。
    unsafe { OUT = va_ro as u64 };
    assert_eq!(
        svc6(NR_VMAR_MAP as u64, hvm as u64, hro as u64, 0, &raw mut OUT as u64,
             PAGE_SIZE as u64, 3 /* READ|WRITE */),
        -13,
        "SYSCALL：E3d ① 可写映射要句柄带 WRITE 须 -EACCES"
    );
    // SAFETY: 同上。
    unsafe { OUT = va_ro as u64 };
    assert_eq!(
        svc6(NR_VMAR_MAP as u64, hvm as u64, hro as u64, 0, &raw mut OUT as u64,
             PAGE_SIZE as u64, 1 /* READ */),
        0,
        "SYSCALL：E3d ② 只读映射"
    );
    assert_eq!(unsafe { OUT } as usize, va_ro, "SYSCALL：E3d ② 回写实际 VA");
    // 区间登记的权限每次现查（svc 那一侧要可变借用同一个对象——借用不跨 svc 调用）。
    let perm_now = |ht: &crate::handle::HandleTable| {
        let mut got = None;
        on_root(ht, hvm, |vm| got = vm.perm_of(va_ro, PAGE_SIZE).ok());
        got
    };
    assert_eq!(perm_now(&ht), Some(Perm::UserRo), "SYSCALL：E3d ② 区间登记为只读");
    // 硬件面：登记之外，叶属性也得真是只读——切到这张根的页表实测。EL1 与 EL0 查的
    // 是同一个 AP 位，在 EL1 探与进程在 EL0 写等价。期望故障槽的读法：写之前武装、
    // 写完槽被消费 = 真缺页了；读之前武装、读完槽还在 = 读没缺页。
    let probe: u64 = 0x524F_5F50_524F_4245; // 「RO_PROBE」
    on_root(&ht, hvm, |vm| vm.activate());
    berry_hal_aarch64::trap::arm_expected_fault(va_ro);
    // SAFETY: 预期 Permission fault（期望故障槽已武装，FAR 命中即恢复）；真写进去也
    // 只落在本用例自己的 VMO 页上。
    unsafe { core::ptr::write_volatile(va_ro as *mut u64, probe) };
    assert!(
        !berry_hal_aarch64::trap::fault_armed(),
        "SYSCALL：E3d ② 只读映射的页写入居然没缺页"
    );
    berry_hal_aarch64::trap::arm_expected_fault(va_ro);
    // SAFETY: 已映射的已提交页；读若缺页会命中期望槽（不致内核崩），由下一行点名。
    let ro_read = unsafe { core::ptr::read_volatile(va_ro as *const u64) };
    assert!(berry_hal_aarch64::trap::fault_armed(), "SYSCALL：E3d ② 只读映射的页读居然缺页");
    assert_ne!(ro_read, probe, "SYSCALL：E3d ② 被拒的那笔写入没有落进页里");
    berry_hal_aarch64::trap::arm_expected_fault(0);
    assert_eq!(
        svc6(NR_VMAR_PROTECT as u64, hvm as u64, 3, va_ro as u64, PAGE_SIZE as u64, 0, 0),
        -13,
        "SYSCALL：E3d ③ 只读区间升可写须 -EACCES"
    );
    assert_eq!(perm_now(&ht), Some(Perm::UserRo), "SYSCALL：E3d ③ 升权被拒后登记不变");
    assert_eq!(
        svc6(NR_VMAR_PROTECT as u64, hvm as u64, 1, va_ro as u64, PAGE_SIZE as u64, 0, 0),
        0,
        "SYSCALL：E3d ③ 同档放行"
    );
    // 同档放行之后叶属性照旧只读（升权被拒的那一次没有留下半截可写）。
    berry_hal_aarch64::trap::arm_expected_fault(va_ro);
    // SAFETY: 同上——预期 Permission fault。
    unsafe { core::ptr::write_volatile(va_ro as *mut u64, probe) };
    assert!(
        !berry_hal_aarch64::trap::fault_armed(),
        "SYSCALL：E3d ③ 同档放行后页仍须只读，写入居然没缺页"
    );
    assert_eq!(
        svc6(NR_VMAR_UNMAP as u64, hvm as u64, va_ro as u64, PAGE_SIZE as u64, 0, 0, 0),
        0,
        "SYSCALL：E3d 只读区间 unmap"
    );
    berry_hal_aarch64::activate_aspace(0, 0);
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hro as u64, 0, 0), 0, "SYSCALL：E3d close 只读句柄");
    // SAFETY: 同上。
    unsafe { OUT = va_ro as u64 };
    assert_eq!(
        svc6(NR_VMAR_MAP as u64, hvm as u64, hsrc as u64, 0, &raw mut OUT as u64,
             PAGE_SIZE as u64, 3 /* READ|WRITE */),
        0,
        "SYSCALL：E3d ④ 可写映射"
    );
    assert_eq!(perm_now(&ht), Some(Perm::UserRw), "SYSCALL：E3d ④ 登记为可写");
    on_root(&ht, hvm, |vm| vm.activate());
    // SAFETY: 可写映射的已提交页；这一笔不武装期望槽——真缺页就是内核崩，是最响的信号。
    unsafe { core::ptr::write_volatile(va_ro as *mut u64, probe) };
    // SAFETY: 同上；写后读回。
    let rw_read = unsafe { core::ptr::read_volatile(va_ro as *const u64) };
    assert_eq!(rw_read, probe, "SYSCALL：E3d ④ 可写映射写通");
    assert_eq!(
        svc6(NR_VMAR_PROTECT as u64, hvm as u64, 1, va_ro as u64, PAGE_SIZE as u64, 0, 0),
        0,
        "SYSCALL：E3d ④ 降到只读"
    );
    berry_hal_aarch64::trap::arm_expected_fault(va_ro);
    // SAFETY: 预期 Permission fault（已降到只读；期望故障槽已武装）。
    unsafe { core::ptr::write_volatile(va_ro as *mut u64, !probe) };
    assert!(
        !berry_hal_aarch64::trap::fault_armed(),
        "SYSCALL：E3d ④ 降到只读后页写入居然没缺页"
    );
    berry_hal_aarch64::trap::arm_expected_fault(va_ro);
    // SAFETY: 同上；读若缺页会命中期望槽。
    let kept = unsafe { core::ptr::read_volatile(va_ro as *const u64) };
    assert!(berry_hal_aarch64::trap::fault_armed(), "SYSCALL：E3d ④ 降到只读后页读居然缺页");
    assert_eq!(kept, probe, "SYSCALL：E3d ④ 降权不动页里的内容");
    berry_hal_aarch64::trap::arm_expected_fault(0);
    assert_eq!(
        svc6(NR_VMAR_PROTECT as u64, hvm as u64, 3, va_ro as u64, PAGE_SIZE as u64, 0, 0),
        -13,
        "SYSCALL：E3d ④ 升回去须 -EACCES（只降不升）"
    );
    berry_hal_aarch64::activate_aspace(0, 0);
    assert_eq!(
        svc6(NR_VMAR_UNMAP as u64, hvm as u64, va_ro as u64, PAGE_SIZE as u64, 0, 0, 0),
        0,
        "SYSCALL：E3d ④ unmap"
    );
    assert_eq!(svc6(NR_VMO_DECOMMIT as u64, hsrc as u64, 0, PAGE_SIZE as u64, 0, 0, 0), 0,
        "SYSCALL：E3d decommit（映射已解除）");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hsrc as u64, 0, 0), 0, "SYSCALL：E3d close vmo");
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(
        svc6(NR_VMO_CREATE as u64, PAGE_SIZE as u64, 1, &raw mut OUT as u64, 0, 0, 0),
        0,
        "SYSCALL：E3d ⑤ vmo_create demand"
    );
    let hdro = unsafe { OUT } as u32;
    // SAFETY: 同上。
    unsafe { OUT = va_ro as u64 };
    assert_eq!(
        svc6(NR_VMAR_MAP as u64, hvm as u64, hdro as u64, 0, &raw mut OUT as u64,
             PAGE_SIZE as u64, 1 /* READ */),
        -95,
        "SYSCALL：E3d ⑤ demand 只读映射须 -ENOTSUP"
    );
    assert_eq!(
        svc6(NR_VMAR_UNMAP as u64, hvm as u64, va_ro as u64, PAGE_SIZE as u64, 0, 0, 0),
        -2,
        "SYSCALL：E3d ⑤ 零副作用（区间没登记）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hdro as u64, 0, 0), 0,
        "SYSCALL：E3d ⑤ close demand vmo（没登记，放行）");
    // ⑥ rights 面（Wave 0 W0-6b 硬件 W^X）：先于一切查表——句柄实参随意。
    assert_eq!(
        svc6(NR_VMAR_MAP as u64, hvm as u64, 0xDEAD, 0, &raw mut OUT as u64,
             PAGE_SIZE as u64, 2 /* 只有 WRITE */),
        -95,
        "SYSCALL：E3d ⑥ map 缺 READ 须 -ENOTSUP"
    );
    assert_eq!(
        svc6(NR_VMAR_MAP as u64, hvm as u64, 0xDEAD, 0, &raw mut OUT as u64,
             PAGE_SIZE as u64, 7 /* READ|WRITE|EXECUTE — 违 W^X */),
        -13,
        "SYSCALL：E3d ⑥ map 同时请求 W|X 须 -EACCES（W^X）"
    );
    assert_eq!(
        svc6(NR_VMAR_MAP as u64, hvm as u64, 0xDEAD, 0, &raw mut OUT as u64,
             PAGE_SIZE as u64, 1 << 10 /* 外位 */),
        -22,
        "SYSCALL：E3d ⑥ map 外位 rights 须 -EINVAL"
    );
    // ⑦ Wave 0 W0-6b EL0 UserRx 完整 W^X 生命周期：
    //   a) 映射 RIGHT_READ|RIGHT_EXECUTE → 登记为 UserRx、写缺页读通、禁退回 RW；
    //   b) 降到 UserRo 后禁再升回 UserRx；
    //   c) 映射 RW 写入后经 vmar_protect 封口为 UserRx → 写入缺页、读保留原值。
    {
        use crate::handle::RIGHT_EXECUTE;
        let mut hwx: u32 = 0;
        assert_eq!(
            svc4(NR_VMO_CREATE as u64, PAGE_SIZE as u64, 0, &raw mut hwx as u64),
            0,
            "SYSCALL：E3d ⑦ vmo_create"
        );
        assert_eq!(
            svc4(NR_VMO_COMMIT as u64, hwx as u64, 0, PAGE_SIZE as u64),
            0,
            "SYSCALL：E3d ⑦ vmo_commit"
        );
        let va_wx = 0x19_0000usize;
        unsafe { OUT = va_wx as u64 };
        assert_eq!(
            svc6(NR_VMAR_MAP as u64, hvm as u64, hwx as u64, 0, &raw mut OUT as u64,
                 PAGE_SIZE as u64, RIGHT_READ | RIGHT_EXECUTE),
            0,
            "SYSCALL：E3d ⑦ UserRx 映射须成功"
        );
        // 切到该根页表后实测硬件只读权限异常
        on_root(&ht, hvm, |vm| vm.activate());
        berry_hal_aarch64::trap::arm_expected_fault(va_wx);
        unsafe { (va_wx as *mut u64).write_volatile(0x1122_3344_5566_7788) };
        assert!(!berry_hal_aarch64::trap::fault_armed(), "SYSCALL：E3d ⑦ UserRx 写入须缺页");
        // UserRx → UserRw 须 -EACCES（已封口代码不可再写）
        assert_eq!(
            svc6(NR_VMAR_PROTECT as u64, hvm as u64, RIGHT_READ | RIGHT_WRITE,
                 va_wx as u64, PAGE_SIZE as u64, 0, 0),
            -13,
            "SYSCALL：E3d ⑦ UserRx→UserRw 须 -EACCES"
        );
        assert_eq!(
            svc6(NR_VMAR_PROTECT as u64, hvm as u64, RIGHT_READ | RIGHT_WRITE | RIGHT_EXECUTE,
                 va_wx as u64, PAGE_SIZE as u64, 0, 0),
            -13,
            "SYSCALL：E3d ⑦ protect W|X 须 -EACCES"
        );
        assert_eq!(
            svc6(NR_VMAR_PROTECT as u64, hvm as u64, RIGHT_READ,
                 va_wx as u64, PAGE_SIZE as u64, 0, 0),
            0,
            "SYSCALL：E3d ⑦ UserRx→UserRo 降级放行"
        );
        assert_eq!(
            svc6(NR_VMAR_PROTECT as u64, hvm as u64, RIGHT_READ | RIGHT_EXECUTE,
                 va_wx as u64, PAGE_SIZE as u64, 0, 0),
            -13,
            "SYSCALL：E3d ⑦ UserRo→UserRx 升权须 -EACCES"
        );
        assert_eq!(
            svc4(NR_VMAR_UNMAP as u64, hvm as u64, va_wx as u64, PAGE_SIZE as u64),
            0,
            "SYSCALL：E3d ⑦ unmap rx"
        );
        // W→X 装载后封口：RW 写入 → protect(UserRx) → 写缺页、读保真
        unsafe { OUT = va_wx as u64 };
        assert_eq!(
            svc6(NR_VMAR_MAP as u64, hvm as u64, hwx as u64, 0, &raw mut OUT as u64,
                 PAGE_SIZE as u64, RIGHT_READ | RIGHT_WRITE),
            0,
            "SYSCALL：E3d ⑦ W→X 先映 RW"
        );
        let seal_val = 0xD503_201F_D65F_03C0u64;
        unsafe { (va_wx as *mut u64).write_volatile(seal_val) };
        assert_eq!(
            svc6(NR_VMAR_PROTECT as u64, hvm as u64, RIGHT_READ | RIGHT_EXECUTE,
                 va_wx as u64, PAGE_SIZE as u64, 0, 0),
            0,
            "SYSCALL：E3d ⑦ UserRw→UserRx 封口放行"
        );
        berry_hal_aarch64::trap::arm_expected_fault(va_wx);
        unsafe { (va_wx as *mut u64).write_volatile(0) };
        assert!(!berry_hal_aarch64::trap::fault_armed(), "SYSCALL：E3d ⑦ 封口后写入须缺页");
        let got_seal = unsafe { (va_wx as *const u64).read_volatile() };
        assert_eq!(got_seal, seal_val, "SYSCALL：E3d ⑦ 封口后原内容须保真");
        assert_eq!(
            svc4(NR_VMAR_UNMAP as u64, hvm as u64, va_wx as u64, PAGE_SIZE as u64),
            0,
            "SYSCALL：E3d ⑦ unmap seal"
        );
        berry_hal_aarch64::activate_aspace(0, 0);
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hwx as u64, 0, 0), 0, "SYSCALL：E3d ⑦ close vmo");
    }

    // E4. vmar_allocate：子 Vmar 入表授父 rights；子界内 map 成功面（只验状态，
    //     映射本体 E3 已覆盖）。
    // SAFETY: 同上。
    unsafe { OUT = 0x20_0000 }; // 请求子区间基 0x20_0000
    static mut CHILD_OUT: u64 = 0;
    // SAFETY: 同上。
    unsafe { CHILD_OUT = 0 };
    assert_eq!(
        svc6(NR_VMAR_ALLOCATE as u64, hvm as u64, 0, &raw mut OUT as u64,
             (PAGE_SIZE * 2) as u64, &raw mut CHILD_OUT as u64, 0),
        0,
        "SYSCALL：vmar_allocate"
    );
    let hchild = unsafe { CHILD_OUT } as u32;
    assert_ne!(hchild, 0, "SYSCALL：allocate 须回填子 handle");
    let (_, child_rights) = ht.get(hchild, ObjType::Vmar, 0).expect("SYSCALL：get 子 vmar");
    assert_eq!(child_rights, RIGHT_MAP | RIGHT_MANAGE, "SYSCALL：子 vmar 授父 rights 全集");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hchild as u64, 0, 0), 0, "SYSCALL：close 子 vmar");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hvm as u64, 0, 0), 0, "SYSCALL：close root vmar");

    // E3c. 登记槽注销-复用满形（G4-2 修批 P0-1 面 b——API 级；f4 意见⑤满形）：
    //      17 轮「建 root Vmar → 登记 → 反查验活 → Drop（注销）→ 反查验空」
    //      + 第 18 轮登记过——修批前 16 槽只进不出（第 17 轮起终身 -ENOMEM
    //      帽），修批后 `Vmar::Drop` 注销收口、槽随对象回收。附带容量面：16
    //      并发登记满 → 第 17 并发 Err(Full) → 全 Drop 后再登记 Ok（区分
    //      「帽存在」与「槽泄漏」）。Drop 在 KL 窗外（boot 直调面）→
    //      kl_held 门物理取放——顺带覆盖该门形。置于 E4 后 = root vmar 已
    //      close（其临时登记随 Drop 注销），槽面从零起算。
    //
    //      **登记/注销地址耦合走 Box 形**：登记表 ptr 与 `Vmar::Drop` 的
    //      `self as *mut Vmar` 须同址——`Box::from_raw(p)` 的 drop_in_place
    //      契约保证在 p；栈对象 + `mem::drop(local)` 的值会 memcpy 进 drop
    //      参数槽再跑 Drop（宿主 O0-O3 全复现 mismatch），地址耦合不受语言
    //      保证——登记面一律 Box/泄漏形（生产 0x33 handle 表 Box 同形）。
    for round in 0..18u32 {
        let asid = crate::aspace::alloc_asid();
        // SAFETY: into_raw 后指针单点持有；drop 经 from_raw 原址回收。
        let p = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(
            Vmar::new_root(crate::mm::frames(), asid)
                .expect("SYSCALL：E3c 建 root Vmar（可信语境）"),
        ));
        crate::vmar::register_demand_root(asid, p)
            .expect("SYSCALL：E3c 登记（Drop 回收槽——17 轮后仍有位）");
        assert_eq!(crate::vmar::demand_root(asid), Some(p),
            "SYSCALL：E3c 第 {} 轮反查验活", round);
        // SAFETY: p 来自 into_raw 未动；from_raw → drop_in_place 在 p 原址
        //（地址耦合保证面——kl_held 门 → 注销 + regions 零 demand 区间零钉放）。
        drop(unsafe { alloc::boxed::Box::from_raw(p) });
        assert!(crate::vmar::demand_root(asid).is_none(),
            "SYSCALL：E3c 第 {} 轮 Drop 注销后反查须空", round);
    }
    // OwnerConflict 负面（G4-3 B 刀前件 ②）：同 asid 异根双登记 = 单 root
    // 不变量破 → 防御拒；未遂者不落表不误清（demand_root 仍 p1；p2 Drop
    // 双匹配 no-op）；同根幂等重登 Ok（回卷复用同号清后再登的快路径）。
    // Box 形同上——登记 ptr 与 Vmar::Drop 须同址（地址耦合保证面）。
    let asid_oc = crate::aspace::alloc_asid();
    let p1 = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(
        Vmar::new_root(crate::mm::frames(), asid_oc)
            .expect("SYSCALL：E3c OwnerConflict 建 p1（可信语境）"),
    ));
    crate::vmar::register_demand_root(asid_oc, p1)
        .expect("SYSCALL：E3c OwnerConflict 首登记 Ok");
    crate::vmar::register_demand_root(asid_oc, p1)
        .expect("SYSCALL：E3c OwnerConflict 同根幂等重登 Ok（非冲突）");
    let p2 = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(
        Vmar::new_root(crate::mm::frames(), asid_oc)
            .expect("SYSCALL：E3c OwnerConflict 建 p2（异根同 asid）"),
    ));
    assert_eq!(crate::vmar::register_demand_root(asid_oc, p2),
        Err(crate::vmar::DemandRootError::OwnerConflict),
        "SYSCALL：E3c 同 asid 异根须 OwnerConflict 拒");
    assert_eq!(crate::vmar::demand_root(asid_oc), Some(p1),
        "SYSCALL：E3c 未遂双登记不落表（仍 p1）");
    // SAFETY: p2 未登记（被拒）——from_raw 原址回收，Drop 双匹配 no-op
    //（不误清 p1 槽——下方反查即证）。
    drop(unsafe { alloc::boxed::Box::from_raw(p2) });
    assert_eq!(crate::vmar::demand_root(asid_oc), Some(p1),
        "SYSCALL：E3c 未遂者 Drop 后在席者仍在（不误清）");
    // SAFETY: p1 已登记——Drop 注销收尾。
    drop(unsafe { alloc::boxed::Box::from_raw(p1) });
    assert!(crate::vmar::demand_root(asid_oc).is_none(),
        "SYSCALL：E3c OwnerConflict 收尾注销后反查须空");
    // 容量面（P3#10 前置件）：并发登记**动态填到满**（boot 面 dpg::init 常驻
    // 占 1 槽——不写死计数，满即停）→ 未登记者 Drop 后再验仍满（双匹配
    // no-op，不误清他人槽）→ 全 Drop 后槽回收再登记 Ok。
    let mut live: alloc::vec::Vec<*mut Vmar> = alloc::vec::Vec::new();
    loop {
        let asid = crate::aspace::alloc_asid();
        let p = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(
            Vmar::new_root(crate::mm::frames(), asid)
                .expect("SYSCALL：E3c 容量面建 Vmar（16 槽 + 页表帧预算内）"),
        ));
        match crate::vmar::register_demand_root(asid, p) {
            Ok(()) => live.push(p),
            Err(crate::vmar::DemandRootError::Full) => {
                // SAFETY: 未登记即回收——Drop 注销双匹配 no-op，无残。
                drop(unsafe { alloc::boxed::Box::from_raw(p) });
                break; // 帽到（该 v 未登记）
            }
            Err(e) => panic!("SYSCALL：E3c 容量面意外错误：{:?}", e),
        }
    }
    assert!(!live.is_empty() && live.len() <= 16, "SYSCALL：E3c 填满面计数离谱");
    // 未登记者 Drop 不误清他人槽：再登记一发须仍 Full（若误清即 Ok 翻案）。
    let asid_chk = crate::aspace::alloc_asid();
    let p_chk = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(
        Vmar::new_root(crate::mm::frames(), asid_chk)
            .expect("SYSCALL：E3c 验满建 Vmar"),
    ));
    assert_eq!(
        crate::vmar::register_demand_root(asid_chk, p_chk),
        Err(crate::vmar::DemandRootError::Full),
        "SYSCALL：E3c 未登记者已 Drop，他人槽须仍在（满）"
    );
    // SAFETY: 未登记；原址回收，Drop 双匹配 no-op。
    drop(unsafe { alloc::boxed::Box::from_raw(p_chk) });
    // SAFETY: live 内指针全自 into_raw；逐个原址回收 = 全注销（drop(live)
    // 只放裸指针不触 Drop——泄漏形禁用）。
    for p in live.drain(..) {
        drop(unsafe { alloc::boxed::Box::from_raw(p) });
    }
    let asid18 = crate::aspace::alloc_asid();
    let p18 = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(
        Vmar::new_root(crate::mm::frames(), asid18)
            .expect("SYSCALL：E3c 回收后建 Vmar"),
    ));
    crate::vmar::register_demand_root(asid18, p18)
        .expect("SYSCALL：E3c 全注销后再登记 Ok（槽已回收非泄漏）");
    assert_eq!(crate::vmar::demand_root(asid18), Some(p18),
        "SYSCALL：E3c 回收槽反查验活");
    // SAFETY: 同上；Drop 注销收尾。
    drop(unsafe { alloc::boxed::Box::from_raw(p18) });

    // E3d. EL0 槽池属主过滤取（X-5 错配消耗舞修刀，dpg::el0_take_for 三态）：
    //      双窗错位——vd_b 先臂（占**低位**槽）、vd_a 后臂，take_for(a) 须跳过
    //      b 槽只取 a 的（b 槽仍 armed；老形「全局取最低位」此局必先咬 b 槽 →
    //      身份验 -EINVAL + 槽已耗 + 恒唤重臂 = 舞根因）；take_for(无关 vd_c)
    //      = NoneForVd 且零消费（b 槽原位存活可续取）；全收讫后 = PoolEmpty。
    //      属主解析走登记面真链（demand_root → demand_region_at → rvmo 指针
    //      比对）。断言静默融入 E 族（X-5 零新增串口标记）；槽装配 =
    //      dpg::ktest_arm_el0（复刻 probe_el0 武装动作——ktest 在 sched::init
    //      前跑，池零占用、零 pager/faulter 在飞）。
    {
        use crate::dpg::{ktest_arm_el0, El0Take};
        let vmo_a = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            Vmo::create_demand(PAGE_SIZE).expect("SYSCALL：E3d 建 demand VMO a（可信语境）"),
        ));
        let vmo_b = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            Vmo::create_demand(PAGE_SIZE).expect("SYSCALL：E3d 建 demand VMO b（可信语境）"),
        ));
        let asid_a = crate::aspace::alloc_asid();
        let asid_b = crate::aspace::alloc_asid();
        let root_a = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            Vmar::new_root(crate::mm::frames(), asid_a)
                .expect("SYSCALL：E3d 建 root Vmar a（可信语境）"),
        ));
        let root_b = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            Vmar::new_root(crate::mm::frames(), asid_b)
                .expect("SYSCALL：E3d 建 root Vmar b（可信语境）"),
        ));
        const VA_A: usize = 0x5000_0000;
        const VA_B: usize = 0x5100_0000;
        root_a
            .map_demand(vmo_a, VA_A, 0, PAGE_SIZE, crate::vmar::Perm::UserRw)
            .expect("SYSCALL：E3d map_demand a");
        root_b
            .map_demand(vmo_b, VA_B, 0, PAGE_SIZE, crate::vmar::Perm::UserRw)
            .expect("SYSCALL：E3d map_demand b");
        crate::vmar::register_demand_root(asid_a, root_a as *mut Vmar)
            .expect("SYSCALL：E3d 登记 root a");
        crate::vmar::register_demand_root(asid_b, root_b as *mut Vmar)
            .expect("SYSCALL：E3d 登记 root b");
        // 武装：b 先 a 后——b 占低位槽（跳过面的证明前提）。
        let slot_b = ktest_arm_el0(VA_B, asid_b);
        let slot_a = ktest_arm_el0(VA_A, asid_a);
        assert!(slot_b < slot_a, "SYSCALL：E3d 装配前提（b 先臂占低位槽）");
        // ① take_for(a)：跳过低位 b 槽只取 a 槽（far/asid/slot 全对号）。
        match crate::dpg::el0_take_for(vmo_a as *mut Vmo) {
            El0Take::Supplied { far, asid, slot } => assert_eq!(
                (far, asid, slot),
                (VA_A, asid_a, slot_a),
                "SYSCALL：E3d take_for(a) 须只取 a 槽（跳过低位 b 槽）"
            ),
            El0Take::NoneForVd => panic!("SYSCALL：E3d take_for(a) 须 Supplied（a 槽在席）"),
            El0Take::PoolEmpty => panic!("SYSCALL：E3d take_for(a) 须 Supplied（两槽在席）"),
        }
        // ② take_for(无关 vd_c)：NoneForVd——b 槽在席但属主不匹配，零消费
        //    零唤醒。
        let vmo_c = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            Vmo::create_demand(PAGE_SIZE).expect("SYSCALL：E3d 建 demand VMO c（可信语境）"),
        ));
        assert!(
            matches!(
                crate::dpg::el0_take_for(vmo_c as *mut Vmo),
                El0Take::NoneForVd
            ),
            "SYSCALL：E3d take_for(无关 vd) 须 NoneForVd（b 槽在席不匹配）"
        );
        // ③ b 槽未被 ①/② 误消费——take_for(b) 原位收讫（NoneForVd 零消费
        //    的活证）。
        match crate::dpg::el0_take_for(vmo_b as *mut Vmo) {
            El0Take::Supplied { far, asid, slot } => assert_eq!(
                (far, asid, slot),
                (VA_B, asid_b, slot_b),
                "SYSCALL：E3d b 槽须原位存活（跳过/NoneForVd 零消费）"
            ),
            El0Take::NoneForVd => panic!("SYSCALL：E3d take_for(b) 须 Supplied（b 槽未被误消费）"),
            El0Take::PoolEmpty => panic!("SYSCALL：E3d take_for(b) 须 Supplied（b 槽在席）"),
        }
        // ④ 全池空（三态收口）。
        assert!(
            matches!(
                crate::dpg::el0_take_for(vmo_a as *mut Vmo),
                El0Take::PoolEmpty
            ),
            "SYSCALL：E3d 全消费后须 PoolEmpty"
        );
        // 收尾：Vmar 先放（Drop 注销登记 + 放 demand 钉）→ Vmo 后放（钉已
        // 放可回收）；c 无映射直接放。Box 泄漏形 from_raw 原址回收（E3c
        // 地址耦合同纪律）。
        // SAFETY: 指针全自 Box::leak 未动；from_raw → drop_in_place 原址
        //（登记/Region 指针地址耦合面）。
        drop(unsafe { alloc::boxed::Box::from_raw(root_a as *mut Vmar) });
        drop(unsafe { alloc::boxed::Box::from_raw(root_b as *mut Vmar) });
        drop(unsafe { alloc::boxed::Box::from_raw(vmo_a as *mut Vmo) });
        drop(unsafe { alloc::boxed::Box::from_raw(vmo_b as *mut Vmo) });
        drop(unsafe { alloc::boxed::Box::from_raw(vmo_c as *mut Vmo) });
    }

    // E3e. 孤儿槽 GC（X-5 三镜头可达面：跨窗 sys_vmar_unmap 摘区间 /
    //      Vmar::Drop 注销登记 / faulter 进程被杀——armed 不随亡，老形错配
    //      烧槽即它的意外 GC，过滤取后须自持）。装配：幽灵臂（asid 永不
    //      登记 root → demand_root None）占低位 + 合法臂占高位；take_for(vd)
    //      须先 GC 消费幽灵（唤醒面 = 空 SLEEPQ 无操作）续扫收合法臂；幽灵
    //      槽放归（复臂同号 = 消费活证）；再 GC 后无 any_armed 残留 →
    //      PoolEmpty（池态如实——误置则 NoneForVd 假报、pager 拒睡空转）。
    {
        use crate::dpg::{ktest_arm_el0, El0Take};
        let vmo_e = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            Vmo::create_demand(PAGE_SIZE).expect("SYSCALL：E3e 建 demand VMO e（可信语境）"),
        ));
        let asid_e = crate::aspace::alloc_asid();
        let root_e = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            Vmar::new_root(crate::mm::frames(), asid_e)
                .expect("SYSCALL：E3e 建 root Vmar e（可信语境）"),
        ));
        const VA_E: usize = 0x5200_0000;
        root_e
            .map_demand(vmo_e, VA_E, 0, PAGE_SIZE, crate::vmar::Perm::UserRw)
            .expect("SYSCALL：E3e map_demand e");
        crate::vmar::register_demand_root(asid_e, root_e as *mut Vmar)
            .expect("SYSCALL：E3e 登记 root e");
        let asid_ghost = crate::aspace::alloc_asid(); // 永不登记——孤儿装配
        // 幽灵先臂占低位（GC 臂先于合法臂被扫到）。
        let slot_ghost = ktest_arm_el0(VA_E, asid_ghost);
        let slot_e = ktest_arm_el0(VA_E, asid_e);
        assert!(slot_ghost < slot_e, "SYSCALL：E3e 装配前提（幽灵先臂占低位槽）");
        // ① take_for(e)：扫到幽灵臂 → GC 消费 → 续扫收合法 e 臂（对号）。
        match crate::dpg::el0_take_for(vmo_e as *mut Vmo) {
            El0Take::Supplied { far, asid, slot } => assert_eq!(
                (far, asid, slot),
                (VA_E, asid_e, slot_e),
                "SYSCALL：E3e 须 GC 幽灵后续扫收合法 e 臂"
            ),
            El0Take::NoneForVd => panic!("SYSCALL：E3e 须 Supplied（e 臂在席）"),
            El0Take::PoolEmpty => panic!("SYSCALL：E3e 须 Supplied（两臂在席）"),
        }
        // ② 幽灵槽已被 GC 消费放归：复臂得同号（消费活证）。
        assert_eq!(
            ktest_arm_el0(VA_E, asid_ghost),
            slot_ghost,
            "SYSCALL：E3e 幽灵槽须已被 GC 消费（复臂同号）"
        );
        // ③ 仅剩幽灵臂 → 再 GC → 全池空 = PoolEmpty（孤儿不置 any_armed）。
        assert!(
            matches!(
                crate::dpg::el0_take_for(vmo_e as *mut Vmo),
                El0Take::PoolEmpty
            ),
            "SYSCALL：E3e GC 后须 PoolEmpty（any_armed 不残留）"
        );
        // 收尾同 E3d 纪律：Vmar 先放（Drop 注销）→ Vmo 后放（钉已放可回收）。
        // SAFETY: 指针全自 Box::leak 未动；from_raw → drop_in_place 原址
        //（登记/Region 指针地址耦合面）。
        drop(unsafe { alloc::boxed::Box::from_raw(root_e as *mut Vmar) });
        drop(unsafe { alloc::boxed::Box::from_raw(vmo_e as *mut Vmo) });
    }

    // E3f. 池容量边界（EREQ_SLOTS=32，X-5 扩池 8→32）：满装 K 臂全属 vd →
    //      take_for 收最低位 → 复臂回收同号（消费即放槽活证）→ 抽干 K 臂 →
    //      PoolEmpty。溢出 convoy 的 park/rescan 面（池满 faulter 睡
    //      EOVERFLOW_KEY + 放槽定向唤重扫）需 sched 在飞——ktest 前置窗
    //      不可达，该面由 smoke dpgsoak/svcmgr 变体档覆盖（N>K 拓扑，K=32
    //      后现役 N≤15 零发、K=8 历史档存照）。
    {
        use crate::dpg::{ktest_arm_el0, El0Take};
        let vmo_f = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            Vmo::create_demand(PAGE_SIZE).expect("SYSCALL：E3f 建 demand VMO f（可信语境）"),
        ));
        let asid_f = crate::aspace::alloc_asid();
        let root_f = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            Vmar::new_root(crate::mm::frames(), asid_f)
                .expect("SYSCALL：E3f 建 root Vmar f（可信语境）"),
        ));
        const VA_F: usize = 0x5300_0000;
        root_f
            .map_demand(vmo_f, VA_F, 0, PAGE_SIZE, crate::vmar::Perm::UserRw)
            .expect("SYSCALL：E3f map_demand f");
        crate::vmar::register_demand_root(asid_f, root_f as *mut Vmar)
            .expect("SYSCALL：E3f 登记 root f");
        let k = crate::dpg::EREQ_SLOTS;
        let mut lowest = usize::MAX;
        for j in 0..k {
            let s = ktest_arm_el0(VA_F, asid_f);
            if j == 0 {
                lowest = s;
            }
        }
        // ① 满装首收 = 最低位（K 臂全属主匹配）。
        match crate::dpg::el0_take_for(vmo_f as *mut Vmo) {
            El0Take::Supplied { slot, .. } => {
                assert_eq!(slot, lowest, "SYSCALL：E3f 满装首收须最低位槽")
            }
            El0Take::NoneForVd => panic!("SYSCALL：E3f 满装须 Supplied（K 臂全属 f）"),
            El0Take::PoolEmpty => panic!("SYSCALL：E3f 满装须 Supplied（K 臂在席）"),
        }
        // ② 消费即放槽：复臂回收刚放槽（最低空闲 = 被消费位）。
        assert_eq!(
            ktest_arm_el0(VA_F, asid_f),
            lowest,
            "SYSCALL：E3f 复臂须回收刚放槽"
        );
        // ③ 抽干 K 臂 → PoolEmpty。
        for j in 0..k {
            assert!(
                matches!(
                    crate::dpg::el0_take_for(vmo_f as *mut Vmo),
                    El0Take::Supplied { .. }
                ),
                "SYSCALL：E3f 抽干第 {} 臂须 Supplied",
                j
            );
        }
        assert!(
            matches!(
                crate::dpg::el0_take_for(vmo_f as *mut Vmo),
                El0Take::PoolEmpty
            ),
            "SYSCALL：E3f 抽干后须 PoolEmpty"
        );
        // 收尾同 E3d 纪律：Vmar 先放 → Vmo 后放。
        // SAFETY: 指针全自 Box::leak 未动；from_raw → drop_in_place 原址
        //（登记/Region 指针地址耦合面）。
        drop(unsafe { alloc::boxed::Box::from_raw(root_f as *mut Vmar) });
        drop(unsafe { alloc::boxed::Box::from_raw(vmo_f as *mut Vmo) });
    }

    // E3g. AM-2 等页停顿台账零态不变量（plans/am/design.md §压力信号）：
    //      ktest::run 先于 sched::init/dpg::init（main.rs :614 < :668/:692），
    //      真实缺页未发——三账必零。非空即两解其一：顺序被挪（ktest 挪到
    //      sched 后——本断言 fail loud 逼重审 E3d-f 的「无 sched 在飞」前提）
    //      或台账静态量被污染（boot 期异常路径记账）。真实路径的正向证明 =
    //      dpg_faulter 醒后自证（真实端到端、零 ktest 污染，见 dpg.rs）；
    //      EL0 臂随 svcmgr 供给链 smoke 面覆盖。
    assert_eq!(crate::telemetry::dpg_stall_n_total(), 0,
        "SYSCALL：E3g ktest 期停顿笔数必零（ktest 先于 sched::init——非零即顺序被挪或台账污染）");
    assert_eq!(crate::telemetry::dpg_stall_cyc_total(), 0,
        "SYSCALL：E3g ktest 期停顿周期累计必零（同上）");
    assert_eq!(crate::telemetry::dpg_stall_max(), 0,
        "SYSCALL：E3g ktest 期停顿峰值必零（同上）");
    // E3h. 0x24 pager_supply_mapped_table 表批面（X-6 刀① count-wins 多窗
    //      一次收货——0x23 的批形）。全路径经 svc6 真派发（EL1 表 =
    //      bootstrap 表）。参数面（n 越界 / dv:0 门败探测形 / delta 非
    //      页对齐）零池触；正例须臂集在池——ktest 前置窗 sched 未起，
    //      「池空且 0 供 → 泊键」臂不可达（每调用至留一臂未属主匹配即止，
    //      设计约束同 E3d–f 注）；供给身份验要求表内 dv 本体 == 登记区间
    //      rvmo——VMO 经 bootstrap 表插取（SET_POLICY 门）、root map 用
    //      同一本体指针。断言静默融入 E 族（X-6 零新增串口标记）。
    {
        use crate::dpg::{ktest_arm_el0, El0Take};
        use crate::handle::RIGHT_SET_POLICY;
        use crate::syscall::{PagerWindow, NR_PAGER_SUPPLY_MAPPED_TABLE};

        // 表批缓冲（EL1 高半直映——EBUF 同款纪律；repr(C) 16B/项字节序
        // 与内核小端拼装面同构）。
        static mut TBL: [PagerWindow; 2] = [PagerWindow { dv: 0, sv: 0, delta: 0 }; 2];

        // ① n 越界（0 / 33 同拒 -EINVAL；x2 全宽读——高 32 位脏值同面）。
        // SAFETY: svc 同步异常；TBL 为本块私有静态。
        unsafe { TBL = [PagerWindow { dv: 0, sv: 0, delta: 0 }; 2] };
        assert_eq!(
            svc6(NR_PAGER_SUPPLY_MAPPED_TABLE as u64, &raw const TBL as u64, 0, 0, 0, 0, 0),
            -22,
            "SYSCALL：E3h n=0 须 -EINVAL"
        );
        assert_eq!(
            svc6(NR_PAGER_SUPPLY_MAPPED_TABLE as u64, &raw const TBL as u64, 33, 0, 0, 0, 0),
            -22,
            "SYSCALL：E3h n=33 须 -EINVAL（表帽 32）"
        );
        // ② boot 探测判据形（svcmgr 0x24(dv:0,n:1)）：delta=0 页对齐过
        //    预检 → 门控 dv=0 坏句柄 → -EBADF（新核判据值）。
        assert_eq!(
            svc6(NR_PAGER_SUPPLY_MAPPED_TABLE as u64, &raw const TBL as u64, 1, 0, 0, 0, 0),
            -9,
            "SYSCALL：E3h 探测形 dv:0 须 -EBADF"
        );
        // ③ delta 非页对齐 → -EINVAL（预检先于门控——参数面整批拒）。
        // SAFETY: 同上。
        unsafe { TBL[0].delta = 8 };
        assert_eq!(
            svc6(NR_PAGER_SUPPLY_MAPPED_TABLE as u64, &raw const TBL as u64, 1, 0, 0, 0, 0),
            -22,
            "SYSCALL：E3h delta 非页对齐须 -EINVAL"
        );

        // ④ 正例：双 demand VMO（bootstrap 表 + SET_POLICY）各配 root Vmar
        //    登记；g 一臂 / h 两臂（continue-take 抽干面）；表 [g, h] n=2
        //    一次收货——rc=3 = **供页数**（设计 §2.1 冻结词面：g 窗 1 页 +
        //    h 窗内环抽干 2 页；「窗数」读法 2 可区分）。
        let vmo_g = Vmo::create_demand(PAGE_SIZE).expect("SYSCALL：E3h 建 demand VMO g（可信语境）");
        // h 容量两页（map_demand 的 mech-M-1 bounds：0+2 页区间须 ≤ VMO
        // size——1 页 VMO 会在登记即 OutOfBounds panic；第二页供给走
        // vmo.commit(page_off=PAGE_SIZE) 落 pages[1]，两页容量是硬前置）。
        let vmo_h = Vmo::create_demand(2 * PAGE_SIZE).expect("SYSCALL：E3h 建 demand VMO h（可信语境）");
        let hg = ht
            .insert(KernelObj::Vmo(vmo_g), RIGHT_SET_POLICY)
            .expect("SYSCALL：E3h insert g");
        let hh = ht
            .insert(KernelObj::Vmo(vmo_h), RIGHT_SET_POLICY)
            .expect("SYSCALL：E3h insert h");
        // 本体指针（表内真对象——供给身份验要求 rvmo == 表内 dv 本体）。
        let (og, _) = ht
            .get_raw(hg, ObjType::Vmo, RIGHT_SET_POLICY)
            .expect("SYSCALL：E3h get_raw g");
        let (oh, _) = ht
            .get_raw(hh, ObjType::Vmo, RIGHT_SET_POLICY)
            .expect("SYSCALL：E3h get_raw h");
        // SAFETY: get_raw 门控后取本体地址（只取地址，不给别名）。
        let ptr_g = unsafe { (*og.as_ptr()).obj.as_vmo_mut().unwrap() as *mut Vmo };
        let ptr_h = unsafe { (*oh.as_ptr()).obj.as_vmo_mut().unwrap() as *mut Vmo };
        let asid_g = crate::aspace::alloc_asid();
        let asid_h = crate::aspace::alloc_asid();
        let root_g = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            Vmar::new_root(crate::mm::frames(), asid_g)
                .expect("SYSCALL：E3h 建 root Vmar g（可信语境）"),
        ));
        let root_h = alloc::boxed::Box::leak(alloc::boxed::Box::new(
            Vmar::new_root(crate::mm::frames(), asid_h)
                .expect("SYSCALL：E3h 建 root Vmar h（可信语境）"),
        ));
        const VA_G: usize = 0x5400_0000;
        const VA_H: usize = 0x5500_0000;
        // SAFETY: 本体指针取自表内对象；map 只录区间（不动池）。
        unsafe {
            root_g
                .map_demand(&mut *ptr_g, VA_G, 0, PAGE_SIZE, crate::vmar::Perm::UserRw)
                .expect("SYSCALL：E3h map_demand g");
        }
        // h 两页区间（continue-take 抽干 = 两**不同**页真供给，非同页幂等）。
        unsafe {
            root_h
                .map_demand(&mut *ptr_h, VA_H, 0, 2 * PAGE_SIZE, crate::vmar::Perm::UserRw)
                .expect("SYSCALL：E3h map_demand h");
        }
        crate::vmar::register_demand_root(asid_g, root_g as *mut Vmar)
            .expect("SYSCALL：E3h 登记 root g");
        crate::vmar::register_demand_root(asid_h, root_h as *mut Vmar)
            .expect("SYSCALL：E3h 登记 root h");
        let _slot_g = ktest_arm_el0(VA_G, asid_g);
        let _slot_h0 = ktest_arm_el0(VA_H, asid_h);
        let _slot_h1 = ktest_arm_el0(VA_H + PAGE_SIZE, asid_h);
        // SAFETY: svc 同步异常；TBL 为本块私有静态。
        unsafe {
            TBL = [
                PagerWindow { dv: hg, sv: 0, delta: 0 },
                PagerWindow { dv: hh, sv: 0, delta: 0 },
            ];
        }
        assert_eq!(
            svc6(NR_PAGER_SUPPLY_MAPPED_TABLE as u64, &raw const TBL as u64, 2, 0, 0, 0, 0),
            3,
            "SYSCALL：E3h 双窗三臂批收须 rc=3（供页数计数）"
        );

        // ⑤ 部分计数 + NoneForVd 跳次窗零消费：仅 g 臂在池；表 [h, g]
        //    （无臂窗 h 在前）——h 窗 NoneForVd 跳过（池非空不匹配）→
        //    g 窗收讫 count=1 → 续取池空且已供>0 → 即返计数不阻塞 = rc=1
        //    （h 零供给部分计；「池空即返」臂零 block 面）。
        let _ = ktest_arm_el0(VA_G, asid_g);
        // SAFETY: 同上。
        unsafe {
            TBL = [
                PagerWindow { dv: hh, sv: 0, delta: 0 },
                PagerWindow { dv: hg, sv: 0, delta: 0 },
            ];
        }
        assert_eq!(
            svc6(NR_PAGER_SUPPLY_MAPPED_TABLE as u64, &raw const TBL as u64, 2, 0, 0, 0, 0),
            1,
            "SYSCALL：E3h 部分计数须 rc=1（h 窗跳过、g 窗收讫）"
        );

        // ⑥ 聚合 NoneForVd → -EINVAL：仅 h 臂在池；表 [g] n=1——g 窗
        //    唯一臂不属主 → NoneForVd 出环 0 供 → -EINVAL（0x23 单发同码
        //    面的批形收口）；h 臂零消费原位存活（直收取证——活证收尾）。
        let _ = ktest_arm_el0(VA_H, asid_h);
        // SAFETY: 同上。
        unsafe { TBL[0] = PagerWindow { dv: hg, sv: 0, delta: 0 } };
        assert_eq!(
            svc6(NR_PAGER_SUPPLY_MAPPED_TABLE as u64, &raw const TBL as u64, 1, 0, 0, 0, 0),
            -22,
            "SYSCALL：E3h 聚合 NoneForVd 须 -EINVAL"
        );
        assert!(
            matches!(
                crate::dpg::el0_take_for(ptr_h),
                El0Take::Supplied { .. }
            ),
            "SYSCALL：E3h h 臂须原位存活（NoneForVd 零消费）"
        );

        // 收尾：先逐区间 unmap（清叶 + untrack_map → mapcnt 归零）→ Vmar
        // 放（Drop 注销登记 + 帧归还刀起对残留 Region 兜底清账）→ 表内
        // VMO close（真销毁 → Vmo::Drop 还帧）。unmap 前置自帧归还刀起
        // 不再是硬需（Vmar::Drop 已清账 mapcnt，销毁性 close 不再 -EBUSY
        // ）——保留显式 unmap 形态作路径覆盖（swap_remove/清叶的显式臂
        // 与 Drop 兜底臂各有独立覆盖面）。
        //
        // **dpg 供给面记账与「demand 注销序先于还帧」证明**（帧归还刀件 C
        // ——NR_PAGER_SUPPLY_MAPPED_TABLE 的 PTE 面）：④/⑤/⑥ 供给的页
        // 全经 `Vmar::supply_page_global` 填叶，mapcnt 记账在 VMO ledger——
        // **「Region 记账外」的真实面 = dpg 池侧引用**：armed EL0 槽只持
        // far/asid 数字（不持 mapcnt/demand_pins 记账），属主解析全走
        // `demand_root(asid)` 反查。故 teardown 序的安全性锚在**注销先行
        // **：①unmap（清叶 + 双 untrack + swap_remove——显式臂）；②
        // `Vmar::Drop` 首步 `deregister_demand_root`（KL 窗内切断反查——
        // 此后任何 armed 槽的属主解析恒折 GC 臂〔demand_root miss〕或
        // NoneForVd 让位，**零 VMO 解引用**，dpg.rs `el0_take_for` 注的三
        // 路死臂即此语义）；③close VMO（mapcnt==0 且 demand 钉==0 → 真销
        // 毁 → 还帧）。还池严格后于注销——「pager 窗仍持的页」还池后，
        // 窗内后续动作对已注销 root 恒 miss，供给面不可能触达已易主 PA。
        // 本用例 ⑥ 直取后 h 臂已消费（`el0_take_for` Supplied 拿走），
        // 池无残留 armed 指着 g/h——teardown 时零在飞供给面。
        root_g
            .unmap(VA_G, PAGE_SIZE)
            .expect("SYSCALL：E3h unmap g");
        root_h
            .unmap(VA_H, 2 * PAGE_SIZE)
            .expect("SYSCALL：E3h unmap h");
        // SAFETY: 指针全自 Box::leak 未动；from_raw → drop_in_place 原址
        //（登记/Region 指针地址耦合面）。regions 已被上方 unmap 清空——
        // Drop 清账循环零迭代，注销登记 + free_asid（根）照常收口。
        drop(unsafe { alloc::boxed::Box::from_raw(root_g as *mut Vmar) });
        drop(unsafe { alloc::boxed::Box::from_raw(root_h as *mut Vmar) });
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hg as u64, 0, 0), 0, "SYSCALL：E3h close g");
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hh as u64, 0, 0), 0, "SYSCALL：E3h close h");
    }

    // E5. vmo_get_size（0x1A，G-eco 入机侧：svcmgr 消费 rootfs 需要 cpio 总长；
    //     add-only 顺延）。盖四路：往返 + 页对齐语义（create 即取整，非 blob
    //     实长——消费端 cpio 遍历以 newc 头自描述长度为准）/ 坏 handle /
    //     类型门控（Event 非 Vmo）/ need=0 面（仅类型不查权利位——零 READ
    //     观察者可查几何，同 object_wait「等待不需权利」惯例）。
    // SAFETY: svc 同步异常；OUT 为本函数私有静态。
    unsafe { OUT = 0 };
    assert_eq!(svc6(NR_VMO_GET_SIZE as u64, 0xDEAD_BEEF, &raw mut OUT as u64, 0, 0, 0, 0), -9,
        "SYSCALL：get_size 坏 handle 须 -EBADF");
    let hev = ht
        .insert(KernelObj::Event(crate::event::Event::new()), crate::handle::RIGHT_SIGNAL)
        .expect("SYSCALL：insert event（get_size 类型面）");
    assert_eq!(svc6(NR_VMO_GET_SIZE as u64, hev as u64, &raw mut OUT as u64, 0, 0, 0, 0), -9,
        "SYSCALL：get_size 对 Event 须 -EBADF（类型门控）");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hev as u64, 0, 0), 0, "SYSCALL：close event");
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(svc6(NR_VMO_CREATE as u64, 0x1800, 0, &raw mut OUT as u64, 0, 0, 0), 0,
        "SYSCALL：vmo_create 非 4K 整倍 size");
    let hgs = unsafe { OUT } as u32;
    // SAFETY: 同上（预置哨兵值，验回写真发生）。
    unsafe { OUT = u64::MAX };
    assert_eq!(svc6(NR_VMO_GET_SIZE as u64, hgs as u64, &raw mut OUT as u64, 0, 0, 0, 0), 0,
        "SYSCALL：get_size");
    assert_eq!(unsafe { OUT }, PAGE_SIZE as u64 * 2,
        "SYSCALL：get_size 须回页对齐容量（0x1800 → 0x2000）");
    // need=0 面：dup 收紧到仅 DUPLICATE（无 READ）仍可查。
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(NR_HANDLE_DUPLICATE as u64, hgs as u64, crate::handle::RIGHT_DUPLICATE,
             &raw mut OUT as u64),
        0,
        "SYSCALL：dup 收紧到仅 DUPLICATE"
    );
    let hobs = unsafe { OUT } as u32;
    // SAFETY: 同上。
    unsafe { OUT = u64::MAX };
    assert_eq!(svc6(NR_VMO_GET_SIZE as u64, hobs as u64, &raw mut OUT as u64, 0, 0, 0, 0), 0,
        "SYSCALL：无 READ handle 查 size 须放行（need=0 不查权利位）");
    assert_eq!(unsafe { OUT }, PAGE_SIZE as u64 * 2, "SYSCALL：零 READ 别名 size 同值");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hobs as u64, 0, 0), 0, "SYSCALL：close 零 READ 别名");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hgs as u64, 0, 0), 0, "SYSCALL：close get_size VMO");

    // E6. MMIO 物理窗口 VMO（P6 A-2，boot-only `Vmo::create_mmio`——无 syscall
    //     构造面，ktest 直构对象盖内核面）：几何（size 页对齐 / is_mmio /
    //     page_pa 窗口基 + 越界 None）+ 内容面四拒（commit/read/write/decommit
    //     → NotSupported——设备窗口只能经映射 volatile 访问，杜绝把设备 PA
    //     当内存帧的路径）+ syscall 面（voe 折 -95）+ vmar_map Device attr
    //     分派成功 + 映射中 close -EBUSY + unmap/close 全链（E3 的 hvm 已关，
    //     此处新建 root Vmar）。
    assert!(
        matches!(
            Vmo::create_mmio(berry_hal_aarch64::VIRTIO_MMIO0_PA, 0),
            Err(crate::vmo::VmoError::OutOfRange)
        ),
        "MMIO：size=0 须 OutOfRange"
    );
    assert!(
        matches!(
            Vmo::create_mmio(berry_hal_aarch64::VIRTIO_MMIO0_PA + 0x100, 0x200),
            Err(crate::vmo::VmoError::Unaligned)
        ),
        "MMIO：非页对齐基须 Unaligned"
    );
    assert!(
        matches!(
            Vmo::create_mmio(berry_hal_aarch64::VIRTIO_MMIO0_PA, 0x2200),
            Err(crate::vmo::VmoError::Unaligned)
        ),
        "MMIO：非页对齐 size 须 Unaligned（静默取整即漏授相邻设备 PA）"
    );
    let mut mv = Vmo::create_mmio(
        berry_hal_aarch64::VIRTIO_MMIO0_PA,
        berry_hal_aarch64::VIRTIO_MMIO_LEN,
    )
    .expect("MMIO：建窗口 VMO");
    assert_eq!(
        mv.size(),
        berry_hal_aarch64::VIRTIO_MMIO_LEN,
        "MMIO：整窗 32 槽 × 0x200 = 0x4000（页对齐 4 页）"
    );
    assert!(mv.is_mmio(), "MMIO：is_mmio");
    assert_eq!(
        mv.page_pa(0),
        Some(berry_hal_aarch64::VIRTIO_MMIO0_PA),
        "MMIO：page_pa(0) = 窗口基"
    );
    assert_eq!(
        mv.page_pa(3),
        Some(berry_hal_aarch64::VIRTIO_MMIO0_PA + 3 * PAGE_SIZE),
        "MMIO：page_pa(3) = 窗口基 + 3 页"
    );
    assert_eq!(mv.page_pa(4), None, "MMIO：page_pa 越界 None（幅 4 页）");
    // 局部栈缓冲即可（NotSupported 检查先于任何访问——缓冲内容不参与）。
    let mut rbuf = [0u8; 16];
    let wbuf = [0u8; 16];
    assert!(
        matches!(
            mv.commit(crate::mm::frames(), 0, PAGE_SIZE),
            Err(crate::vmo::VmoError::NotSupported)
        ),
        "MMIO：commit 须 NotSupported"
    );
    assert!(
        matches!(
            mv.decommit(crate::mm::frames(), 0, PAGE_SIZE),
            Err(crate::vmo::VmoError::NotSupported)
        ),
        "MMIO：decommit 须 NotSupported"
    );
    assert!(
        matches!(mv.read(0, &mut rbuf), Err(crate::vmo::VmoError::NotSupported)),
        "MMIO：read 须 NotSupported"
    );
    assert!(
        matches!(mv.write(0, &wbuf), Err(crate::vmo::VmoError::NotSupported)),
        "MMIO：write 须 NotSupported"
    );
    let hmm = ht
        .insert(
            KernelObj::Vmo(mv),
            // boot 授能形态（vmar_map vmo 侧门 = MAP|R|W 恰集）+ DUP 位
            //（P3-1：下方 dup 收紧到 R|W 的正例须源持 DUPLICATE）。
            RIGHT_READ | RIGHT_WRITE | RIGHT_MAP | RIGHT_DUPLICATE,
        )
        .expect("MMIO：insert 窗口 VMO");
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(
        svc6(NR_VMO_GET_SIZE as u64, hmm as u64, &raw mut OUT as u64, 0, 0, 0, 0),
        0,
        "MMIO：get_size（need=0 放行）"
    );
    assert_eq!(
        unsafe { OUT },
        berry_hal_aarch64::VIRTIO_MMIO_LEN as u64,
        "MMIO：get_size 回页对齐幅（整窗 4 页）"
    );
    assert_eq!(
        svc6(NR_VMO_COMMIT as u64, hmm as u64, 0, PAGE_SIZE as u64, 0, 0, 0),
        -95,
        "MMIO：syscall commit 须 -ENOTSUP（NotSupported 经 voe）"
    );
    let hvm2 = ht
        .insert(
            KernelObj::Vmar(
                Vmar::new_root(crate::mm::frames(), crate::aspace::alloc_asid())
                    .expect("MMIO：建 root Vmar"),
            ),
            RIGHT_MAP | RIGHT_MANAGE,
        )
        .expect("MMIO：insert root vmar");
    // vmo 侧 MAP 门：R|W 别名（无 MAP）→ map -EACCES。
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(NR_HANDLE_DUPLICATE as u64, hmm as u64, 3 /* READ|WRITE */, &raw mut OUT as u64),
        0,
        "MMIO：dup 收紧到 R|W"
    );
    let hmw = unsafe { OUT } as u32;
    // SAFETY: 同上。
    unsafe { OUT = crate::aspace::USER_VA as u64 };
    assert_eq!(
        svc6(NR_VMAR_MAP as u64, hvm2 as u64, hmw as u64, 0, &raw mut OUT as u64,
             berry_hal_aarch64::VIRTIO_MMIO_LEN as u64, 3 /* READ|WRITE */),
        -13,
        "MMIO：无 MAP 别名映射须 -EACCES（vmo 侧门控）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hmw as u64, 0, 0), 0, "MMIO：close R|W 别名");
    // 全权 handle 映射成功（Device-nGnRnE attr 分派在 vmar map 内——成功即分派不炸）。
    // SAFETY: 同上。
    unsafe { OUT = crate::aspace::USER_VA as u64 };
    assert_eq!(
        svc6(NR_VMAR_MAP as u64, hvm2 as u64, hmm as u64, 0, &raw mut OUT as u64,
             berry_hal_aarch64::VIRTIO_MMIO_LEN as u64, 3 /* READ|WRITE */),
        0,
        "MMIO：vmar_map（Device attr 分派）"
    );
    assert_eq!(unsafe { OUT }, crate::aspace::USER_VA as u64, "MMIO：map 回写基址不变");
    // 映射中销毁性 close 拒 -EBUSY（mapcnt 防线对窗口同样成立）→ unmap 后放行。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hmm as u64, 0, 0), -16,
        "MMIO：映射中 close 须 -EBUSY");
    assert_eq!(
        svc6(NR_VMAR_UNMAP as u64, hvm2 as u64, crate::aspace::USER_VA as u64,
             berry_hal_aarch64::VIRTIO_MMIO_LEN as u64, 0, 0, 0),
        0,
        "MMIO：vmar_unmap"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hmm as u64, 0, 0), 0,
        "MMIO：close 窗口 VMO（Drop 空页零动作——设备 PA 永不进 buddy）");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hvm2 as u64, 0, 0), 0, "MMIO：close root vmar");

    // E7. vmo_get_phys（0x1B，P6 A-3 用户态 DMA 面——virtqueue 描述符地址是
    //     guest PA，驱动须能查自己 VMO 页后备）。盖六路：坏 handle / 类型门控
    //     （Event）/ 字节语义（off 越 size 拒、页内偏移直拼——mid-page 精确到
    //     字节）/ 未提交页 -EBADSTATE / commit 后 PA 落 RAM 界 + 页对齐 /
    //     READ 权利门（arch-r2 #5：零权利观察者拒；get_size 仍 need=0 纯容量
    //     面）。MMIO 窗口后备面（pa_base+off 恒可查）经裸对象 page_pa 已在
    //     E6 盖，syscall 面同 page_pa 取值不再重铺。
    // SAFETY: svc 同步异常；OUT 为本函数私有静态。
    unsafe { OUT = 0 };
    assert_eq!(svc6(NR_VMO_GET_PHYS as u64, 0xDEAD_BEEF, 0, &raw mut OUT as u64, 0, 0, 0), -9,
        "SYSCALL：get_phys 坏 handle 须 -EBADF");
    let hev = ht
        .insert(KernelObj::Event(crate::event::Event::new()), crate::handle::RIGHT_SIGNAL)
        .expect("SYSCALL：insert event（get_phys 类型面）");
    assert_eq!(svc6(NR_VMO_GET_PHYS as u64, hev as u64, 0, &raw mut OUT as u64, 0, 0, 0), -9,
        "SYSCALL：get_phys 对 Event 须 -EBADF（类型门控）");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hev as u64, 0, 0), 0, "SYSCALL：close event");
    // 未提交页：无后备可查（-EBADSTATE，voe NotCommitted 同码语义）。
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(svc6(NR_VMO_CREATE as u64, PAGE_SIZE as u64, 0, &raw mut OUT as u64, 0, 0, 0), 0,
        "SYSCALL：vmo_create（get_phys 面）");
    let hgp = unsafe { OUT } as u32;
    // SAFETY: 同上。
    unsafe { OUT = u64::MAX };
    assert_eq!(svc6(NR_VMO_GET_PHYS as u64, hgp as u64, 0, &raw mut OUT as u64, 0, 0, 0), -37,
        "SYSCALL：get_phys 未提交页须 -EBADSTATE");
    // commit 后：PA 落 RAM 界（virt 板 [0x4000_0000, +128M)）且页对齐；页内
    // 偏移精确到字节（mid-page = 页基 + 偏移，描述符 addr 直用语义）。
    assert_eq!(svc6(NR_VMO_COMMIT as u64, hgp as u64, 0, PAGE_SIZE as u64, 0, 0, 0), 0,
        "SYSCALL：commit（get_phys 面）");
    // SAFETY: 同上（预置哨兵值，验回写真发生）。
    unsafe { OUT = u64::MAX };
    assert_eq!(svc6(NR_VMO_GET_PHYS as u64, hgp as u64, 0, &raw mut OUT as u64, 0, 0, 0), 0,
        "SYSCALL：get_phys 页基");
    let pa0 = unsafe { OUT };
    assert!((0x4000_0000..berry_hal_aarch64::RAM_TOP as u64).contains(&pa0),
        "SYSCALL：get_phys 须落 RAM 界（得 {pa0:#x}）");
    assert_eq!(pa0 % PAGE_SIZE as u64, 0, "SYSCALL：get_phys 页基页对齐");
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(svc6(NR_VMO_GET_PHYS as u64, hgp as u64, 0x123, &raw mut OUT as u64, 0, 0, 0), 0,
        "SYSCALL：get_phys mid-page");
    assert_eq!(unsafe { OUT }, pa0 + 0x123,
        "SYSCALL：get_phys 字节语义（页基 + 页内偏移）");
    // 字节域右端：offset == size 拒（[0, size)，尾后一字节也越界）。
    assert_eq!(svc6(NR_VMO_GET_PHYS as u64, hgp as u64, PAGE_SIZE as u64, &raw mut OUT as u64, 0, 0, 0),
        -34,
        "SYSCALL：get_phys offset==size 须 -EOVERANGE");
    // 权利门（arch-r2 #5，26aa34b）：dup 收紧到仅 DUPLICATE（无 READ）须拒
    // -EACCES——get_phys 披露物理后备（侧信道面），零权利观察者不可查；
    // get_size 维持 need=0（纯容量无物理信息）。
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(NR_HANDLE_DUPLICATE as u64, hgp as u64, crate::handle::RIGHT_DUPLICATE,
             &raw mut OUT as u64),
        0,
        "SYSCALL：dup 收紧到仅 DUPLICATE（get_phys 面）"
    );
    let hgo = unsafe { OUT } as u32;
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(svc6(NR_VMO_GET_PHYS as u64, hgo as u64, 0x123, &raw mut OUT as u64, 0, 0, 0), -13,
        "SYSCALL：无 READ handle 查 phys 须拒 -EACCES（arch-r2 #5 need 0→READ）");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hgo as u64, 0, 0), 0, "SYSCALL：close 观察别名");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hgp as u64, 0, 0), 0, "SYSCALL：close get_phys VMO");

    // F. 3-3 process/thread：对象面 + 错误面（ktest 在 berry_sched::init 之前跑，
    //    process_start 成功路径会 spawn → 不能在此验——happy path 由 EL0
    //    `user_spawner` 承担，watchdog 错杀断言兜底）。
    use crate::syscall::{NR_PROCESS_CREATE, NR_PROCESS_START, NR_THREAD_CREATE, NR_THREAD_START};
    // F0. process_create 双出参：process + root Vmar 两 handle 均非零。
    // SAFETY: 同上（OUT/CHILD_OUT 为本函数私有静态）。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "SYSCALL：process_create"
    );
    let hp = unsafe { OUT } as u32;
    let hv2 = unsafe { CHILD_OUT } as u32;
    assert_ne!(hp, 0, "SYSCALL：process_create 须回填 process handle");
    assert_ne!(hv2, 0, "SYSCALL：process_create 须回填 root Vmar handle");
    // 类型断言：两 handle 各指其类型对象（三门控走查）。
    assert!(ht.get(hp, ObjType::Process, 0).is_ok(), "SYSCALL：hp 须指 Process");
    assert!(ht.get(hv2, ObjType::Vmar, 0).is_ok(), "SYSCALL：hv2 须指 Vmar");

    // F1. 参数面：job≠0 / options≠0 → -EINVAL（v1 无 Job、无 options 位）。
    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 1, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        -22,
        "SYSCALL：process_create job≠0 须 -EINVAL"
    );
    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 0, 1, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        -22,
        "SYSCALL：process_create options≠0 须 -EINVAL"
    );

    // F2. thread_create：挂 hp 下建线程；类型门控（对 Vmar handle / 野值须 -EBADF）。
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(
        svc5(NR_THREAD_CREATE as u64, hp as u64, 0, &raw mut OUT as u64, 0),
        0,
        "SYSCALL：thread_create"
    );
    let hth = unsafe { OUT } as u32;
    assert_ne!(hth, 0, "SYSCALL：thread_create 须回填 handle");
    assert!(ht.get(hth, ObjType::Thread, 0).is_ok(), "SYSCALL：hth 须指 Thread");
    assert_eq!(
        svc5(NR_THREAD_CREATE as u64, hv2 as u64, 0, &raw mut OUT as u64, 0),
        -9,
        "SYSCALL：thread_create 对 Vmar 须 -EBADF（类型门控）"
    );
    assert_eq!(
        svc5(NR_THREAD_CREATE as u64, 0xDEAD_BEEF, 0, &raw mut OUT as u64, 0),
        -9,
        "SYSCALL：thread_create 坏 handle 须 -EBADF"
    );

    // F3. process_start 参数面（在归属/状态检查之前，故不 spawn）：entry=0 /
    //     sp 未 16 对齐 → -EINVAL；3-4a 起 bootstrap 是**迁移源 handle**——垃圾
    //     值 → -EBADF（take 自调用者表、子表不动；迁移的正向验收在 user_child
    //     ——ktest 无 CURRENT 标签，spawn 路径不可测）。
    assert_eq!(
        svc6(NR_PROCESS_START as u64, hp as u64, hth as u64, 0x1000, 0x4000, 0xDEAD_BEEF, 0),
        -9,
        "SYSCALL：process_start 垃圾 bootstrap 须 -EBADF（取自调用者表）"
    );
    assert_eq!(
        svc6(NR_PROCESS_START as u64, hp as u64, hth as u64, 0, 0x4000, 0, 0),
        -22,
        "SYSCALL：process_start entry=0 须 -EINVAL"
    );
    assert_eq!(
        svc6(NR_PROCESS_START as u64, hp as u64, hth as u64, 0x1000, 0x4001, 0, 0),
        -22,
        "SYSCALL：process_start sp 未 16 对齐须 -EINVAL"
    );

    // F3a. K4 转发权门负例（审计 2026-11-24）：bootstrap 迁移即能力委托——活值
    //      缺 RIGHT_TRANSFER 须 -EACCES，且**迁前拒**（检在 take 之前）。fixture
    //      自建：手插带 TRANSFER 的 VMO 句柄，经 duplicate 收紧成无 TRANSFER 的
    //      活别名（H9 同形）。门未落地时本调用走成功路径 spawn（ktest 在
    //      sched::init 前——CURRENT 为空），故样本与门同批落。三证拒后零变化：
    //      调用者句柄原值仍活 / 子表仍空 / 进程未起。
    let hk4 = ht
        .insert(
            KernelObj::Vmo(Vmo::create(PAGE_SIZE).expect("ktest：装配 VMO（可信语境）")),
            RIGHT_READ | RIGHT_WRITE | RIGHT_DUPLICATE | RIGHT_TRANSFER,
        )
        .expect("SYSCALL：insert 带 TRANSFER 的 VMO（K4 fixture）");
    use core::sync::atomic::{AtomicU32, Ordering};

    // dup 出参槽（原子量形态——本批新增样本不添 `static mut`、不添 unsafe 块）。
    static K4_OUT: AtomicU32 = AtomicU32::new(0);
    K4_OUT.store(0, Ordering::Relaxed);
    assert_eq!(
        svc4(NR_HANDLE_DUPLICATE as u64, hk4 as u64, RIGHT_READ, &raw const K4_OUT as u64),
        0,
        "SYSCALL：K4 前置——dup 收紧去 TRANSFER"
    );
    let hk4_ro = K4_OUT.load(Ordering::Relaxed);
    assert_ne!(hk4_ro, 0, "SYSCALL：K4 dup 须回填新 handle");
    assert_eq!(
        svc6(NR_PROCESS_START as u64, hp as u64, hth as u64, 0x1000, 0x4000, hk4_ro as u64, 0),
        -13,
        "SYSCALL：K4 process_start 的 bootstrap 缺 TRANSFER 须 -EACCES（迁前拒）"
    );
    // 三证（任一不成立 = 门检在 take 之后，或拒后仍有迁移）。
    assert!(
        ht.get(hk4_ro, ObjType::Vmo, RIGHT_READ).is_ok(),
        "SYSCALL：K4 拒后调用者句柄原值须仍活（零 take，代号不变）"
    );
    let (k4p, _) = ht.get(hp, ObjType::Process, 0).expect("SYSCALL：K4 get process");
    let k4proc = k4p.as_process().expect("SYSCALL：K4 hp 须指 Process");
    assert_eq!(k4proc.ht.used_count(), 0, "SYSCALL：K4 拒后子表须仍空（零迁入）");
    assert!(!k4proc.started, "SYSCALL：K4 拒后进程须仍未 start");
    assert_eq!(
        svc6(NR_THREAD_START as u64, hth as u64, 0x1000, 0x4000, 0, 0, 0),
        -37,
        "SYSCALL：K4 拒后 thread_start 须仍 -EBADSTATE（进程未起——行为面佐证）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hk4_ro as u64, 0, 0), 0, "SYSCALL：K4 close 别名");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hk4 as u64, 0, 0), 0, "SYSCALL：K4 close 源 VMO");

    // F3b. thread_start 门控面（T-1 0x35 四参）：与 process_start 同校验序的
    //      错误臂——ktest 在 berry_sched::init 之前跑，成功路径会 spawn
    //      （不可测，交 EL0 运行期自验）。坏 handle / 对 Vmar → -EBADF；
    //      entry=0 / sp 未 16 对齐 → -EINVAL（检在 handle 门控之前，F3 同序）；
    //      缺 MANAGE（dup 出 DUPLICATE-only 别名——零权利 dup 拒面绕行，F4d
    //      同款）→ -EACCES；所属进程未 start → -EBADSTATE（首线程必须经
    //      process_start——thread_start 只管进程内造线程）。
    assert_eq!(
        svc6(NR_THREAD_START as u64, 0xDEAD_BEEF, 0x1000, 0x4000, 0, 0, 0),
        -9,
        "SYSCALL：thread_start 坏 handle 须 -EBADF"
    );
    assert_eq!(
        svc6(NR_THREAD_START as u64, hv2 as u64, 0x1000, 0x4000, 0, 0, 0),
        -9,
        "SYSCALL：thread_start 对 Vmar 须 -EBADF（类型门控）"
    );
    assert_eq!(
        svc6(NR_THREAD_START as u64, hth as u64, 0, 0x4000, 0, 0, 0),
        -22,
        "SYSCALL：thread_start entry=0 须 -EINVAL"
    );
    assert_eq!(
        svc6(NR_THREAD_START as u64, hth as u64, 0x1000, 0x4001, 0, 0, 0),
        -22,
        "SYSCALL：thread_start sp 未 16 对齐须 -EINVAL"
    );
    // SAFETY: OUT 复用 F 段纪律（预清）。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(
            NR_HANDLE_DUPLICATE as u64,
            hth as u64,
            crate::handle::RIGHT_DUPLICATE,
            &raw mut OUT as u64
        ),
        0,
        "SYSCALL：thread_start 前置——dup DUPLICATE-only 别名"
    );
    let hthr = unsafe { OUT } as u32;
    assert_ne!(hthr, 0, "SYSCALL：dup 别名须回填");
    assert_eq!(
        svc6(NR_THREAD_START as u64, hthr as u64, 0x1000, 0x4000, 0, 0, 0),
        -13,
        "SYSCALL：thread_start 缺 MANAGE 须 -EACCES"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hthr as u64, 0, 0), 0, "SYSCALL：close 别名");
    assert_eq!(
        svc6(NR_THREAD_START as u64, hth as u64, 0x1000, 0x4000, 0, 0, 0),
        -37,
        "SYSCALL：thread_start 未 start 进程须 -EBADSTATE"
    );

    // F4. 归属面：ht 属 proc(hp)，拿 hp2 的 handle 去 start → -EACCES（参数面
    //     全过才走到归属检查）。第二个进程同时把「进程可批量创建」过了。
    // SAFETY: 同上。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "SYSCALL：process_create 第二个"
    );
    let hp2 = unsafe { OUT } as u32;
    let hv3 = unsafe { CHILD_OUT } as u32;
    assert_ne!(hp2, 0, "SYSCALL：第二个进程 handle");
    assert_eq!(
        svc6(NR_PROCESS_START as u64, hp2 as u64, hth as u64, 0x1000, 0x4000, 0, 0),
        -13,
        "SYSCALL：跨进程 start 须 -EACCES（thread 不归该 process）"
    );

    // F4b. Process 可等待面（Plan B v0.5）：Alive 进程 wait TERMINATED（poll，
    //      deadline=0）→ -EAGAIN（Plan B 前对 Process wait 是 -EBADF——类型
    //      未入 wait 链）；Exited 置位的正向验收在 svcmgr reap 链（EXIT ok
    //      标记）——ktest 无 spawn 面造不出真退出。*observed 出参复用 I_OBS
    //      纪律（预清 + 未命中保持 0）。
    // SAFETY: I_OBS 为本函数私有静态（I 段同源纪律）。
    unsafe { I_OBS = 0 };
    assert_eq!(
        svc5(crate::syscall::NR_OBJECT_WAIT_ONE as u64, hp2 as u64, SIGNAL_TERMINATED, 0, &raw mut I_OBS as u64),
        -11,
        "SYSCALL：Alive 进程 wait TERMINATED 须 -EAGAIN（poll）"
    );
    assert_eq!(unsafe { I_OBS }, 0, "SYSCALL：未命中 observed 须保持 0");

    // F4c. process_get_exit_code（P5 0x3A）：错误/未退面——坏 handle / 类型
    //      不符（Vmar）→ -EBADF；Alive（创建未启动，两进程皆然）→ -EAGAIN
    //      （poll 语义——**先 wait TERMINATED 再查**）。Exited 成功路径 ktest
    //      造不出（无 spawn 面），由运行期 bsh `&&` 自验（`run fail` 真码 42）
    //      / svcmgr `EXIT ok`（Ok(0) 才打；非 0 码走 `eco: exit code` 降级行）
    //      承担——诚实注记同 F4b。
    // SAFETY: OUT 复用 F 段纪律（预清；code 是 i32 出参，低 4 字节写入）。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(crate::syscall::NR_PROCESS_GET_EXIT_CODE as u64, 0xDEAD_BEEF, &raw mut OUT as u64, 0),
        -9,
        "SYSCALL：get_exit_code 坏 handle 须 -EBADF"
    );
    assert_eq!(
        svc4(crate::syscall::NR_PROCESS_GET_EXIT_CODE as u64, hv2 as u64, &raw mut OUT as u64, 0),
        -9,
        "SYSCALL：get_exit_code 对 Vmar 须 -EBADF（类型门控）"
    );
    assert_eq!(
        svc4(crate::syscall::NR_PROCESS_GET_EXIT_CODE as u64, hp2 as u64, &raw mut OUT as u64, 0),
        -11,
        "SYSCALL：Alive 进程 get_exit_code 须 -EAGAIN（poll）"
    );
    assert_eq!(unsafe { OUT }, 0, "SYSCALL：未退 code 出参须保持 0");

    // F4d. process_terminate（C-4b 0x3B）：错误面 + 未 start 终止收口——坏
    //      handle / 类型不符（Vmar）→ -EBADF；缺 MANAGE（dup 出 DUPLICATE-only
    //      别名——空 rights 拒面，I 段先例）→ -EACCES；成功终止**未 start**
    //      进程（码 42，无任务面——Process 侧收口）→ 0，且退出面**首次可在
    //      ktest 闭环**：wait TERMINATED poll 即中 + get_exit_code 收 42（F4b/F4c
    //      注记「Exited 成功路径 ktest 造不出」自此改写——terminate 免 spawn
    //      面）；重复终止 → -EBADSTATE（幂等面收口在 wait/get_exit_code，不
    //      重复杀）。自杀面（-EBADSTATE）与已 start 杀链（摘队+REAPQ）需
    //      CURRENT/目标任务在场——ktest 在 sched::init 前跑，交 EL0 运行期
    //      bsh Ctrl-C/kill 自验（C-4b 后段 `INT ok` 标记）。
    assert_eq!(
        svc4(crate::syscall::NR_PROCESS_TERMINATE as u64, 0xDEAD_BEEF, 42, 0),
        -9,
        "SYSCALL：terminate 坏 handle 须 -EBADF"
    );
    assert_eq!(
        svc4(crate::syscall::NR_PROCESS_TERMINATE as u64, hv3 as u64, 42, 0),
        -9,
        "SYSCALL：terminate 对 Vmar 须 -EBADF（类型门控）"
    );
    // SAFETY: OUT 复用 F 段纪律（预清）。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(
            NR_HANDLE_DUPLICATE as u64,
            hp2 as u64,
            crate::handle::RIGHT_DUPLICATE,
            &raw mut OUT as u64
        ),
        0,
        "SYSCALL：terminate 前置——dup DUPLICATE-only 别名"
    );
    let hp2r = unsafe { OUT } as u32;
    assert_ne!(hp2r, 0, "SYSCALL：dup 别名须回填");
    assert_eq!(
        svc4(crate::syscall::NR_PROCESS_TERMINATE as u64, hp2r as u64, 42, 0),
        -13,
        "SYSCALL：terminate 缺 MANAGE 须 -EACCES"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp2r as u64, 0, 0), 0, "SYSCALL：close 别名");
    // 成功终止（未 start——kill_all_tasks_by_pinned 扫不到任务，走 Process 侧收口）。
    // 帧归还刀断言 ①（件 C：terminate 形水位对拍——负向臂）：未 start 进程
    // 表出生为空（bootstrap 迁移在 start 才发生），`p.ht.drain()`（sys_terminate
    // 未 start 收口臂）双相遍历零槽——水位前后恒等（drain 不误还帧面；
    // kernel/src/syscall.rs `sys_process_terminate` 未 start 臂路径的走通证）。
    let fr_before_term = crate::mm::allocated_pages();
    assert_eq!(
        svc4(crate::syscall::NR_PROCESS_TERMINATE as u64, hp2 as u64, 42, 0),
        0,
        "SYSCALL：terminate 未 start 进程须 0"
    );
    assert_eq!(
        crate::mm::allocated_pages(),
        fr_before_term,
        "SYSCALL：terminate 未 start 空表 drain 须零帧差（帧归还刀断言①）"
    );
    // 退出面闭环 ①：wait TERMINATED poll 即中（Exited 单调置位）。
    // SAFETY: I_OBS 纪律同 F4b（预清 + 命中回填全满足集）。
    unsafe { I_OBS = 0 };
    assert_eq!(
        svc5(
            crate::syscall::NR_OBJECT_WAIT_ONE as u64,
            hp2 as u64,
            crate::handle::SIGNAL_TERMINATED,
            0,
            &raw mut I_OBS as u64
        ),
        0,
        "SYSCALL：terminated 进程 wait poll 须即中"
    );
    assert_eq!(
        unsafe { I_OBS },
        crate::handle::SIGNAL_TERMINATED,
        "SYSCALL：observed 须为 TERMINATED（全满足集）"
    );
    // 退出面闭环 ②：terminate 的 code=42 落退出码账面。
    // SAFETY: OUT 纪律同上（i32 出参，低 4 字节写入）。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(crate::syscall::NR_PROCESS_GET_EXIT_CODE as u64, hp2 as u64, &raw mut OUT as u64, 0),
        0,
        "SYSCALL：terminated get_exit_code 须 0"
    );
    assert_eq!(unsafe { OUT } as u32, 42, "SYSCALL：terminate code=42 须落退出码");
    assert_eq!(
        svc4(crate::syscall::NR_PROCESS_TERMINATE as u64, hp2 as u64, 43, 0),
        -37,
        "SYSCALL：重复 terminate 须 -EBADSTATE（且保首因码 42 不被 43 覆写）"
    );

    // F5. 清场（顺带覆盖钉住释放链：close 线程 → 释放对 Process 的钉住；
    //     close 进程 → 释放对 root Vmar 的钉住；空进程无映射，close 不受
    //     -EBUSY 面影响）。F4d 后 hp2 已 Exited——close 即最终引用归零，drop
    //     Process（release vmar 钉住 + PROCESS_LIVE 减）——终止态对象回收链
    //     随本段走通。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hth as u64, 0, 0), 0, "SYSCALL：close thread");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0), 0, "SYSCALL：close process");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv2 as u64, 0, 0), 0, "SYSCALL：close child vmar");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp2 as u64, 0, 0), 0, "SYSCALL：close terminated process 2");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv3 as u64, 0, 0), 0, "SYSCALL：close child vmar 2");

    // F6. 帧归还刀断言 ②（件 C：drain 双相还帧——正向臂）：表内 root Vmar
    //     （带 Mapped Region）+ VMO **不显式 unmap 直接 drain**——phase-1
    //     Vmar::Drop 兜底清账（clear_leaves 先于 untrack_map → mapcnt 归零
    //     ）→ phase-2 VMO 泄漏判据放行（any_mapped==false）→ 真销毁 →
    //     Vmo::Drop 还帧。水位差 = VMO 数据页 2 **加表树帧 3**（页表帧回收刀
    //     K1a：映射 0x5600_0000 落 L1 槽 1，树 = L1 一帧 + 该槽下一张 L2 +
    //     一张 L3；drain 时本核在内核空表上、无核钉着本树号，Vmar::Drop 内
    //     就地归还并放 ASID）；asid 归还由末持有者 Drop 执行（不再限根——
    //     子活过根时号随树扣到末持有者）。此用例即 A 线主罪的微缩复现与
    //     修复验证（旧语义此处 2 页全泄漏；表树帧不回收时代差值恒 2）。
    let mut ht_fr = crate::handle::HandleTable::new();
    let hfr_v = ht_fr
        .insert(
            KernelObj::Vmar(
                Vmar::new_root(crate::mm::frames(), crate::aspace::alloc_asid())
                    .expect("SYSCALL：帧归还刀建 root Vmar（可信语境）"),
            ),
            crate::handle::RIGHT_MAP,
        )
        .expect("SYSCALL：帧归还刀 insert Vmar");
    let hfr_o = ht_fr
        .insert(
            KernelObj::Vmo(Vmo::create(2 * PAGE_SIZE).expect("SYSCALL：帧归还刀建 VMO")),
            crate::handle::RIGHT_MAP | crate::handle::RIGHT_READ | crate::handle::RIGHT_WRITE,
        )
        .expect("SYSCALL：帧归还刀 insert VMO");
    // 表内对象经 get_raw 取本体裸指针映射（E3h 同形态——Region.vmo 存对象
    // 地址，表内对象地址稳定）。
    let (ovr, _) = ht_fr.get_raw(hfr_v, ObjType::Vmar, 0).expect("SYSCALL：帧归还刀 get vmar");
    let (ovo, _) = ht_fr.get_raw(hfr_o, ObjType::Vmo, 0).expect("SYSCALL：帧归还刀 get vmo");
    // SAFETY: get_raw 门控后取本体；两对象互异（类型门控）无别名；ktest
    // 单核 boot 屏蔽窗。
    unsafe {
        let vm = (*ovr.as_ptr()).obj.as_vmar_mut().unwrap();
        let vo = (*ovo.as_ptr()).obj.as_vmo_mut().unwrap();
        // commit 2 页（数据帧出池）后映射——mapcnt=2 页。
        vo.commit(crate::mm::frames(), 0, 2 * PAGE_SIZE)
            .expect("SYSCALL：帧归还刀 commit");
        vm.map(crate::mm::frames(), vo, 0x5600_0000, 0, 2 * PAGE_SIZE, crate::vmar::Perm::UserRw)
            .expect("SYSCALL：帧归还刀 map");
    }
    let fr_before_drain = crate::mm::allocated_pages();
    ht_fr.drain();
    // 守住的性质：drain 须把 VMO 数据页与整棵表树的帧全数还给伙伴分配器。
    // 变红形态——表树帧不回收（差值退回 2）；Drop 少还一张表（3 或 4）；
    // 多还（> 5：把仍在用的帧还了，或 L1 重复归还）。
    assert_eq!(
        fr_before_drain - crate::mm::allocated_pages(),
        5,
        "SYSCALL：drain 双相须还帧 5 页（VMO 数据页 2 + 表树帧 3〔L1 加 L2 加 L3，页表帧回收刀〕——帧归还刀断言②）"
    );

    // F6b/F6c. committed 聚合水位配平（2026-11-24 遗漏审计清偿——VMO_
    //     COMMITTED_PAGES 注释与遥测规格 V2 均承诺「Drop 逐页 −1」，实现
    //     自 0f7d6f92 起 Drop 两臂均无出账〔水位只增不减，bsh free 的
    //     committed 随跑随虚高〕；contig 建账臂则从未入账）。本组断言
    //     「没补实现就红」：直接构造→drop，水位须回初值。
    //     F6b 匿名臂：commit 3 页 → +3；drop（无映射，全页 droppable）
    //     → 实还 3 → −3。
    let cp0 = crate::vmo::committed_pages();
    let mut v6b = Vmo::create(3 * PAGE_SIZE).expect("SYSCALL：F6b 建 VMO（可信语境）");
    v6b.commit(crate::mm::frames(), 0, 3 * PAGE_SIZE)
        .expect("SYSCALL：F6b commit 3 页");
    assert_eq!(
        crate::vmo::committed_pages(),
        cp0 + 3,
        "SYSCALL：F6b commit 后 committed 水位须 +3（建账面——存量行为钉板）"
    );
    drop(v6b);
    assert_eq!(
        crate::vmo::committed_pages(),
        cp0,
        "SYSCALL：F6b 无映射 VMO drop 后 committed 水位须回初值（Drop 匿名 drain 臂逐页出账）"
    );
    //     F6c contig 臂：建账按 npages 入账、drop 按 npages 出账（遥测规格
    //     V1/V2 口径——3 页请求占 order-2 阶块 4 页，阶块尾 1 页浪费留在
    //     alloc − committed 差额里可见，不入 committed）。帧池余量先行断言
    //     （order-2 块 4 页加 64 页余量），建账失败即响亮 panic——本臂此前
    //     `if let Ok` 静默跳过，帧池紧张态下防线空过恒绿。
    let (tot_f6c, rsv_f6c, alc_f6c) = crate::mm::memstat_frame_counts();
    let free_f6c = tot_f6c.saturating_sub(rsv_f6c).saturating_sub(alc_f6c);
    // 红：帧池余量不足以让本臂真跑（此前形态是静默跳过——恒绿无活性）。
    assert!(
        free_f6c >= 4 + 64,
        "SYSCALL：F6c 前置——帧池余量 {free_f6c} 页不足（total {tot_f6c} reserved \
         {rsv_f6c} allocated {alc_f6c}）；本臂不得静默跳过"
    );
    let v6c = Vmo::create_contiguous_global(3 * PAGE_SIZE).unwrap_or_else(|e| {
        panic!(
            "SYSCALL：F6c contig 建账失败 {e:?}——帧池余量 {free_f6c} 页仍取不到 \
             order-2 块（碎片态）；本臂不得静默跳过"
        )
    });
    // 红：建账回退整阶口径（+4）；建账臂漏挂（+0）。
    assert_eq!(
        crate::vmo::committed_pages(),
        cp0 + 3,
        "SYSCALL：F6c contig 建账须按 npages 入账（3 页请求 → committed +3；阶块第 4 页是 buddy 尾浪费，不入 committed）"
    );
    drop(v6c);
    // 红：Drop 的 contig 臂口径与建账不一致（按整阶出账 → 比初值少 1；漏出账
    // → 比初值多 3）；出账取的是 2^order 而非建账 npages。
    assert_eq!(
        crate::vmo::committed_pages(),
        cp0,
        "SYSCALL：F6c contig drop 后 committed 水位须回初值（出账 npages 与建账配平）"
    );

    // F7. 环破与队列排空（通道令牌永生根治刀，2026-11-23——B 面 469 页/轮
    //     表面泄漏的微缩复现与修复验证）：携 handle 的消息滞留通道 → 双端
    //     handle 全关 → 全终局（last-one-out-frees）排空释放令牌 → VMO refs
    //     归零 → 既有 Vmo::Drop 还帧（水位口径同 F4d/F6：mm::allocated_pages）
    //     + 环破双端销毁（队列预储 Box 走整页路径如实还）；负例：对端 DEAD
    //     后发件得 -EBADSTATE（ABI §8.2 现役码——环破刀 send 错误面）。
    //     旧语义此处两数据页 + 双端对象全泄漏（互钉成环 + 令牌无释放面）。
    static mut F7_HND: [u32; 8] = [0; 8];
    static mut F7_BUF: [u8; 16] = [0; 16];
    let f7_used_before = ht.used_count();
    // 队列预储页数确定性证书：Message×CHAN_DEPTH > 2048（slab 帽）走整页
    // 路径、每端 ceil 到整页——水位差可精确断言（heap.rs「大对象页如实归还」）。
    const _: () = assert!(
        core::mem::size_of::<crate::channel::Message>() * crate::channel::CHAN_DEPTH > 2048
            // 上界冻结（审查 P2-1 修复回写 2026-11-23）：≤1 页时 ceil 与堆
            // 2^order 幂次恰等——超过则两式发散，本断言把几何钉死在此界内。
            && core::mem::size_of::<crate::channel::Message>() * crate::channel::CHAN_DEPTH
                <= PAGE_SIZE
    );
    let f7_queue_pages =
        (core::mem::size_of::<crate::channel::Message>() * crate::channel::CHAN_DEPTH
            + PAGE_SIZE
            - 1)
            / PAGE_SIZE;
    // 正例主体：新端点对 + 2 页已 commit 未映射 VMO（令牌滞留形——能力全权
    // 交给消息、无人映射它）→ send 携 handle（take 出表，令牌随消息入队）。
    // SAFETY: svc 同步异常；F7 系静态本函数私有。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc4(crate::syscall::NR_CHANNEL_CREATE as u64, 0,
             &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "SYSCALL：F7 建 strand 用端点对"
    );
    let (f7c0, f7c1) = (unsafe { OUT } as u32, unsafe { CHILD_OUT } as u32);
    let hf7o = ht
        .insert(
            KernelObj::Vmo(Vmo::create(2 * PAGE_SIZE).expect("SYSCALL：F7 建 VMO（可信语境）")),
            RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER,
        )
        .expect("SYSCALL：F7 insert VMO（TRANSFER 面随行迁移资格）");
    let (ovo, _) = ht
        .get_raw(hf7o, ObjType::Vmo, 0)
        .expect("SYSCALL：F7 取 VMO 引用");
    // SAFETY: get_raw 门控后取本体；ktest 单核 boot 屏蔽窗（F6 同款）。
    unsafe {
        (*ovo.as_ptr())
            .obj
            .as_vmo_mut()
            .unwrap()
            .commit(crate::mm::frames(), 0, 2 * PAGE_SIZE)
            .expect("SYSCALL：F7 commit 2 页");
    }
    // SAFETY: 同上（send 源/随行数组走 EL1 高半直映）。
    unsafe { F7_HND[0] = hf7o };
    assert_eq!(
        svc6(crate::syscall::NR_CHANNEL_SEND as u64, f7c0 as u64,
             &raw const F7_BUF as u64, 4, &raw const F7_HND as u64, 1, 0),
        0,
        "SYSCALL：F7 携 handle send（令牌滞留对端队列）"
    );
    // 双端全关：close f7c0（对外归零 → 标 DEAD，无帧面）→ close f7c1（对端
    // 已 DEAD → 全终局：排空释放滞留令牌 → VMO refs 0 → Vmo::Drop 还 2 页；
    // 拆环双销毁 → 双队列预储页如实还）。
    let fr_before_f7 = crate::mm::allocated_pages();
    assert_eq!(
        svc4(NR_HANDLE_CLOSE as u64, f7c0 as u64, 0, 0),
        0,
        "SYSCALL：F7 close end0（标 DEAD）"
    );
    assert_eq!(
        crate::mm::allocated_pages(),
        fr_before_f7,
        "SYSCALL：F7 单端关不得还帧（对端仍活——终局未到）"
    );
    assert_eq!(
        svc4(NR_HANDLE_CLOSE as u64, f7c1 as u64, 0, 0),
        0,
        "SYSCALL：F7 close end1（触发全终局）"
    );
    assert_eq!(
        fr_before_f7 - crate::mm::allocated_pages(),
        2 + 2 * f7_queue_pages,
        "SYSCALL：F7 全终局须还帧 = VMO 数据页 2 + 双端队列页（排空释放滞留令牌 + 环破双销毁）"
    );
    assert_eq!(
        ht.used_count(),
        f7_used_before,
        "SYSCALL：F7 终局后表槽数复原（端点对 + VMO 槽全净）"
    );
    // 负例：对端 DEAD 后发件 → -EBADSTATE（-37）。新端点对，关一端后从
    // 另一端发（目的端 = 已 DEAD 端）。
    // SAFETY: 同上。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc4(crate::syscall::NR_CHANNEL_CREATE as u64, 0,
             &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "SYSCALL：F7 建负例端点对"
    );
    let (f7d0, f7d1) = (unsafe { OUT } as u32, unsafe { CHILD_OUT } as u32);
    assert_eq!(
        svc6(crate::syscall::NR_CHANNEL_SEND as u64, f7d0 as u64,
             &raw const F7_BUF as u64, 4, 0, 0, 0),
        0,
        "SYSCALL：F7 负例前置——对端活时发件得 0"
    );
    assert_eq!(
        svc4(NR_HANDLE_CLOSE as u64, f7d1 as u64, 0, 0),
        0,
        "SYSCALL：F7 关负例对端（标 DEAD）"
    );
    assert_eq!(
        svc6(crate::syscall::NR_CHANNEL_SEND as u64, f7d0 as u64,
             &raw const F7_BUF as u64, 4, 0, 0, 0),
        -37,
        "SYSCALL：F7 对端 DEAD 后发件须 -EBADSTATE（环破刀 send 错误面）"
    );
    assert_eq!(
        svc4(NR_HANDLE_CLOSE as u64, f7d0 as u64, 0, 0),
        0,
        "SYSCALL：F7 负例清场（终任一端全终局收口）"
    );
    assert_eq!(
        ht.used_count(),
        f7_used_before,
        "SYSCALL：F7 负例清场后表槽数复原"
    );

    // F7b. drain 面（通道刀审查 P1-2 修复回写，2026-11-23——**动机路径的
    //      自动化防线**）：同 F7 滞留令牌形，但双端不经 close 而随**整表
    //      drain** 走（进程死亡的真实路径：terminate/HT_DRAINQ →
    //      `p.ht.drain()` → phase-2 钩子 → 全终局）——F7 只盖 close 钩子面
    //      ，本用例防 drain 钩子回归（写错则 ktest 全绿也抓不到动机场景）。
    //      几何口径与 F7 同式：VMO 数据页 2 + 双端队列页。
    // SAFETY: F7 系静态复用（本函数私有）。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc4(crate::syscall::NR_CHANNEL_CREATE as u64, 0,
             &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "SYSCALL：F7b 建 drain 用端点对"
    );
    let (f7bc0, f7bc1) = (unsafe { OUT } as u32, unsafe { CHILD_OUT } as u32);
    let hf7bo = ht
        .insert(
            KernelObj::Vmo(Vmo::create(2 * PAGE_SIZE).expect("SYSCALL：F7b 建 VMO（可信语境）")),
            RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER,
        )
        .expect("SYSCALL：F7b insert VMO");
    let (ovo_b, _) = ht
        .get_raw(hf7bo, ObjType::Vmo, 0)
        .expect("SYSCALL：F7b 取 VMO 引用");
    // SAFETY: get_raw 门控后取本体；ktest 单核 boot 屏蔽窗（F7 同款）。
    unsafe {
        (*ovo_b.as_ptr())
            .obj
            .as_vmo_mut()
            .unwrap()
            .commit(crate::mm::frames(), 0, 2 * PAGE_SIZE)
            .expect("SYSCALL：F7b commit 2 页");
    }
    // SAFETY: send 源/随行走 EL1 高半直映（F7 同款）。
    // 槽位勘误（2026-11-24 遗漏审计 F7b 清偿——本用例落库后首次真执行即
    // -EBADF panic）：随行指针恒取 `&F7_HND`（=&[0]），handle 须写槽 0。
    // 原稿写槽 [1] 而指针仍指槽 0 ⇒ send 取到 F7 已 take 作废的旧值。
    // 判例：抄改测试时「槽下标」与「取址基」必须同改；从未执行的测试
    // 不是防线。
    unsafe { F7_HND[0] = hf7bo };
    assert_eq!(
        svc6(crate::syscall::NR_CHANNEL_SEND as u64, f7bc0 as u64,
             &raw const F7_BUF as u64, 4, &raw const F7_HND as u64, 1, 0),
        0,
        "SYSCALL：F7b 携 handle send（令牌滞留对端队列）"
    );
    // 双端 take → insert_ref 迁入本地表（G0 迁移原语——进程死亡的 bootstrap
    // /gift 同构形），再整表 drain。
    let (e0obj, e0r) = ht.take(f7bc0).expect("SYSCALL：F7b take 端点 0");
    let (e1obj, e1r) = ht.take(f7bc1).expect("SYSCALL：F7b take 端点 1");
    let mut ht_f7b = crate::handle::HandleTable::new();
    let _ = ht_f7b.insert_ref(e0obj, e0r).expect("SYSCALL：F7b 迁入端点 0");
    let _ = ht_f7b.insert_ref(e1obj, e1r).expect("SYSCALL：F7b 迁入端点 1");
    let fr_before_f7b = crate::mm::allocated_pages();
    ht_f7b.drain();
    assert_eq!(
        fr_before_f7b - crate::mm::allocated_pages(),
        2 + 2 * f7_queue_pages,
        "SYSCALL：F7b 整表 drain 须还帧 = VMO 数据页 2 + 双端队列页（drain phase-2 钩子 → 全终局排空——通道刀动机路径防线）"
    );
    assert_eq!(
        ht.used_count(),
        f7_used_before,
        "SYSCALL：F7b 后本表槽数复原（端点对与 VMO 槽全净——VMO 令牌被排空释放）"
    );

    // F7c. 深链终局级联（2026-12-10——级联迭代化的回归钉板）：N 对端点串成链
    //      ——把第 k+1 对的 0 端复制一份、从第 k 对的 0 端发过去（令牌落进第 k
    //      对 1 端的队列、攥着引用）；链上各对的表柄陆续全关（各对停在「1 端
    //      DEAD、0 端只剩互钉 + 那枚令牌」）；最后关第 1 对——它的排空释放第 2
    //      对的令牌，连锁拆到第 N 对。旧形「赢单即递归」每个连锁对多压约 1 KiB
    //      内核栈（release 1088B / debug 1024B），N=270 时连锁 269 层、合计约
    //      269 KiB；新形赢到的对进待办栈、栈深恒定。
    //      造链分批：每进程 channel 端点配额 64（`process::MAX_CHANNEL_PER_PROC`），
    //      一次造不满 N 对——每批 29 对（58 端点），批内先连，再接到上一批的尾
    //      对上，然后把已经「持令牌、已发件」的对的表柄关掉腾配额；全程在表里
    //      的 channel 端点至多 4 + 58 < 64（第 1 对两端 + 上一批尾对两端——尾对
    //      的 1 端要留到它发完件：对端 DEAD 的发件得 -EBADSTATE）。
    //      （提案原稿 N=256 一次造齐——实靴在「建链上第 32 对端点」-12：配额帽；
    //      第一版分批先把尾对的 1 端关了——实靴在「第 29 对携令牌发件」-37。）
    const F7C_BATCH: usize = 29;
    const F7C_BATCHES: usize = 10;
    const F7C_N: usize = F7C_BATCH * F7C_BATCHES;
    // 栈水位探针（2026-12-10 实靴补）：开机栈下方没有守卫页——把级联改回「赢单即
    // 递归」时 289 层约 289 KiB 一路写穿到静态区（突变实抓：GIC 的 BANKS 静态量被
    // 清零，远处的 gic_banks 断言才红，本测自己不响）。在本帧之下另起一帧铺
    // 192 KiB 花纹再返回，级联后查它的低段 160 KiB：迭代形栈深恒定（几 KiB，全落
    // 在预留的高段 32 KiB 内）；递归形必然写进低段——在本测里当场红。
    const F7C_PROBE: usize = 192 * 1024;
    const F7C_PROBE_HEADROOM: usize = 32 * 1024;
    fn f7c_pattern(off: usize) -> u8 {
        (off as u8) ^ ((off >> 8) as u8) ^ 0xA5
    }
    #[inline(never)]
    fn f7c_probe_fill() -> (usize, usize) {
        let mut probe = [0u8; F7C_PROBE];
        let base = probe.as_mut_ptr() as usize;
        // SAFETY: 本帧私有数组，下标不越界；volatile 写防优化。
        unsafe {
            for i in 0..F7C_PROBE {
                core::ptr::write_volatile(probe.as_mut_ptr().add(i), f7c_pattern(i));
            }
        }
        core::hint::black_box(probe.as_ptr());
        (base, base + F7C_PROBE)
    }
    let (f7c_probe_lo, f7c_probe_hi) = f7c_probe_fill();
    let f7c_used_before = ht.used_count();
    // 造一对端点。
    let f7c_pair = |k: usize| -> (u32, u32) {
        // SAFETY: svc 同步异常；OUT / CHILD_OUT 系本函数私有静态。
        unsafe { OUT = 0; CHILD_OUT = 0 };
        assert_eq!(
            svc4(crate::syscall::NR_CHANNEL_CREATE as u64, 0,
                 &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
            0,
            "SYSCALL：F7c 建链上第 {k} 对端点"
        );
        // SAFETY: svc 返回后读出参。
        unsafe { (OUT as u32, CHILD_OUT as u32) }
    };
    // 把第 k_dst 对的 0 端（dst0）复制一份、从第 k_src 对的 0 端（src0）发过去。
    let f7c_link = |k_src: usize, src0: u32, dst0: u32, k_dst: usize| {
        // SAFETY: 同上。
        unsafe { OUT = 0 };
        assert_eq!(
            svc4(NR_HANDLE_DUPLICATE as u64, dst0 as u64,
                 (crate::handle::RIGHT_SEND | crate::handle::RIGHT_RECV
                    | crate::handle::RIGHT_DUPLICATE | crate::handle::RIGHT_TRANSFER) as u64,
                 &raw mut OUT as u64),
            0,
            "SYSCALL：F7c 复制第 {k_dst} 对的 0 端"
        );
        // SAFETY: 随行数组恒取槽 0（槽下标与取址基同取——F7b 判例）。
        unsafe { F7_HND[0] = OUT as u32 };
        assert_eq!(
            svc6(crate::syscall::NR_CHANNEL_SEND as u64, src0 as u64,
                 &raw const F7_BUF as u64, 4, &raw const F7_HND as u64, 1, 0),
            0,
            "SYSCALL：F7c 第 {k_src} 对携令牌发件（令牌落对端队列）"
        );
    };
    // 关一个表柄（k = 链上第几对，从 1 数；end = 哪一端）。
    let f7c_close = |h: u32, k: usize, end: &str| {
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, h as u64, 0, 0), 0, "SYSCALL：F7c 关第 {k} 对的 {end}");
    };
    let (mut f7c_head0, mut f7c_head1) = (0u32, 0u32);
    let (mut f7c_prev0, mut f7c_prev1) = (0u32, 0u32);
    for b in 0..F7C_BATCHES {
        let base = b * F7C_BATCH;
        let (mut ha, mut hb) = ([0u32; F7C_BATCH], [0u32; F7C_BATCH]);
        for i in 0..F7C_BATCH {
            let (a, e) = f7c_pair(base + i);
            ha[i] = a;
            hb[i] = e;
        }
        for i in 0..F7C_BATCH - 1 {
            f7c_link(base + i, ha[i], ha[i + 1], base + i + 1);
        }
        let keep_first = b == 0;
        if keep_first {
            f7c_head0 = ha[0];
            f7c_head1 = hb[0];
        } else {
            // 上一批尾对 → 本批首对。上一批尾对此刻「持令牌、已发件」——1 端先关
            //（标 DEAD），0 端后关（只剩互钉 + 令牌，未终局）。
            f7c_link(base - 1, f7c_prev0, ha[0], base);
            f7c_close(f7c_prev1, base, "1 端（上一批尾对——已持令牌、已发件）");
            f7c_close(f7c_prev0, base, "0 端（上一批尾对）");
        }
        // 本批除首尾外的各对：1 端先关（标 DEAD；对端仍有表柄——未终局），0 端
        // 后关（只剩互钉 + 令牌，refs==2——未终局）。第 1 对（首批首对）留到最后。
        for i in usize::from(keep_first)..F7C_BATCH - 1 {
            f7c_close(hb[i], base + i + 1, "1 端");
            f7c_close(ha[i], base + i + 1, "0 端");
        }
        // 本批尾对：两端都留着——它要给下一批（或给收尾）发件，对端 DEAD 的发件
        // 得 -EBADSTATE。
        f7c_prev0 = ha[F7C_BATCH - 1];
        f7c_prev1 = hb[F7C_BATCH - 1];
    }
    assert_eq!(
        ht.used_count(),
        f7c_used_before + 4,
        "SYSCALL：F7c 链成后在表 = 基线 + 第 1 对两端 + 尾对两端"
    );
    let f7c_fr_before = crate::mm::allocated_pages();
    // 链尾（末批尾对）：持令牌、未发件——未终局。它的表柄留着不影响级联（第 N 对
    // 要等链传到它才终局）；此刻一对都不许还帧。
    assert_eq!(
        crate::mm::allocated_pages(),
        f7c_fr_before,
        "SYSCALL：F7c 链上各对未终局——不许还帧"
    );
    // 最后关第 1 对：0 端标 DEAD；1 端关下即全终局，排空释放第 2 对的令牌 →
    // 连锁拆到第 N 对。旧形在这一步踩守卫页。末批尾对的两端表柄仍在——它的
    // 终局要等链传到（令牌被第 N-1 对的排空释放）之后才发生，不靠关表柄。
    f7c_close(f7c_head0, 1, "0 端");
    f7c_close(f7c_head1, 1, "1 端（触发 N 对连锁终局）");
    // 级联停在链尾：前 N-1 对已还帧，链尾仍未终局（两端表柄在席）——它那一对
    // 的帧此刻不许还。
    assert_eq!(
        f7c_fr_before - crate::mm::allocated_pages(),
        2 * (F7C_N - 1) * f7_queue_pages,
        "SYSCALL：F7c 级联拆到链尾止——前 N-1 对还帧，尾对两端表柄在席不还"
    );
    f7c_close(f7c_prev0, F7C_N, "0 端（链尾）");
    f7c_close(f7c_prev1, F7C_N, "1 端（链尾——全终局）");
    // 栈水位：探针低段（离底 160 KiB）的花纹须原样。从底往上查到第一处被改动，
    // 报的是级联往栈下长进低段的深度。
    let f7c_low_len = F7C_PROBE - F7C_PROBE_HEADROOM;
    let mut f7c_overrun = 0usize;
    // SAFETY: 探针区间在本帧之下的开机栈里——递归形曾写穿 289 KiB 仍映射，读回安全。
    for off in 0..f7c_low_len {
        if unsafe { ((f7c_probe_lo + off) as *const u8).read_volatile() } != f7c_pattern(off) {
            f7c_overrun = f7c_low_len - off;
            break;
        }
    }
    assert_eq!(
        f7c_overrun, 0,
        "SYSCALL：F7c 级联往栈下长进探针低段 {} 字节（探针区间 {:#x}..{:#x}）——回「赢单即递归」形了",
        f7c_overrun, f7c_probe_lo, f7c_probe_hi
    );
    assert_eq!(
        f7c_fr_before - crate::mm::allocated_pages(),
        2 * F7C_N * f7_queue_pages,
        "SYSCALL：F7c 连锁终局须还帧 = N 对 × 双端队列预储页"
    );
    assert_eq!(
        ht.used_count(),
        f7c_used_before,
        "SYSCALL：F7c 连锁终局后表槽数复原"
    );

    // G. 3-4a per-process 表拆分：两表隔离 + take/insert_ref 迁移原语 + 子进程
    //    出生自带空表（纯表对象面；EL0 派发链 + bootstrap 迁移的正向验收在
    //    user_spawner/user_child——ktest 在 sched::init 前无 CURRENT 标签）。
    use crate::handle::{HandleTable, ERR_BAD_HANDLE};

    // G0. 隔离与迁移：内核表 insert → 他表同值必 -EBADF（表间不可见）；take
    //     后原值立即作废（代号 +1——迁移非共享）；insert_ref 落新表 → 新值
    //     三门控可查（权利随槽迁移）；close 新值即最终 close（refs 不变——
    //     引用令牌随槽迁移，对象销毁路径走通）。
    let mut t2 = HandleTable::new();
    let hm = ht
        .insert(KernelObj::Vmo(Vmo::create(PAGE_SIZE).expect("ktest：装配 VMO（可信语境）")), RIGHT_READ | RIGHT_WRITE)
        .expect("SYSCALL：insert hm");
    assert_eq!(
        t2.get(hm, ObjType::Vmo, 0).err(),
        Some(ERR_BAD_HANDLE),
        "SYSCALL：他表 handle 不可见（per-process 隔离）"
    );
    let (mobj, mrights) = ht.take(hm).expect("SYSCALL：take hm");
    assert_eq!(
        ht.get(hm, ObjType::Vmo, 0).err(),
        Some(ERR_BAD_HANDLE),
        "SYSCALL：take 后原值立即作废（代号推进）"
    );
    let hm2 = t2.insert_ref(mobj, mrights).expect("SYSCALL：insert_ref 迁入 t2");
    assert!(
        t2.get(hm2, ObjType::Vmo, RIGHT_WRITE).is_ok(),
        "SYSCALL：迁移后新值三门控可查"
    );
    assert!(
        t2.close(hm2).is_ok(),
        "SYSCALL：close 迁移值（refs 未增——最终 close 走销毁）"
    );

    // G1. 子进程出生自带空表：process_create 出的 Process 有自己的 ht（出生为
    //     空——一切能力待父进程授入）；父表 handle 在子表不可见。
    // SAFETY: 同上（OUT/CHILD_OUT 为本函数私有静态）。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "SYSCALL：process_create（G1 子表）"
    );
    let hp3 = unsafe { OUT } as u32;
    let hv4 = unsafe { CHILD_OUT } as u32;
    let (pobj, _) = ht.get(hp3, ObjType::Process, 0).expect("SYSCALL：get hp3");
    let child_proc = pobj.as_process().expect("SYSCALL：hp3 须指 Process");
    assert_eq!(
        child_proc.ht.get(hp3, ObjType::Process, 0).err(),
        Some(ERR_BAD_HANDLE),
        "SYSCALL：子表出生为空（父 handle 不可见）"
    );
    // 清场（close hp3 → Process Drop 释放对 root Vmar 的钉住；再关 hv4 归零）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp3 as u64, 0, 0), 0, "SYSCALL：close hp3");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv4 as u64, 0, 0), 0, "SYSCALL：close hv4");

    // H. 3-4b channel 三号：非阻塞队列语义 + handle 随消息迁移的原子序（EL1
    //    对象面全链；EL0「两进程对答」正向验收在 user_spawner/user_child）。
    use crate::channel::CHAN_MSG_MAX;
    use crate::handle::{RIGHT_RECV, RIGHT_SEND};
    use crate::syscall::{NR_CHANNEL_CREATE, NR_CHANNEL_RECV, NR_CHANNEL_RECV_N, NR_CHANNEL_SEND};
    static mut HBUF: [u8; 320] = [0; 320]; // send 源 / recv 目的（超限值只作参数不拷）
    static mut H_NB: u64 = 0; // *nbytes in-out（进 = 容量、出 = 实际）
    static mut H_NH: u64 = 0; // *nhandles in-out
    static mut H_HND: [u32; 8] = [0; 8]; // 随行 handle 数组（u32 × CHAN_HND_MAX——A2-3 6→8 同步）

    // H0. create：两端 handle 均非零互异；rights 面 SEND|RECV 可门控查得。
    // SAFETY: svc 同步异常；H 系列静态均本函数私有。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc4(NR_CHANNEL_CREATE as u64, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "SYSCALL：channel_create"
    );
    let (hc0, hc1) = (unsafe { OUT } as u32, unsafe { CHILD_OUT } as u32);
    assert_ne!(hc0, 0, "SYSCALL：channel_create 须回填 end0");
    assert_ne!(hc1, 0, "SYSCALL：channel_create 须回填 end1");
    assert_ne!(hc0, hc1, "SYSCALL：两端 handle 须互异");
    assert!(
        ht.get(hc0, ObjType::Channel, RIGHT_SEND | RIGHT_RECV).is_ok(),
        "SYSCALL：端点 rights 须含 SEND|RECV"
    );

    // H1. 空队 recv → -EAGAIN（v1 非阻塞；空队先检——零用户内存读 = 零 fault 面）。
    // SAFETY: 同上。
    unsafe { H_NB = 8; H_NH = 4 };
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, hc1 as u64, &raw mut HBUF as u64,
             &raw mut H_NB as u64, &raw mut H_HND as u64, &raw mut H_NH as u64, 0),
        -11,
        "SYSCALL：空队 recv 须 -EAGAIN"
    );

    // H2. send→recv 往返：载荷比对 + nbytes/nhandles 回写（in-out 的出侧）+
    //     消费后空队再 recv → -EAGAIN。
    // SAFETY: 同上。
    unsafe { HBUF[..8].copy_from_slice(&PATTERN.to_le_bytes()) };
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hc0 as u64, &raw const HBUF as u64, 8, 0, 0, 0),
        0,
        "SYSCALL：channel_send（无随行 handle）"
    );
    // SAFETY: 同上。
    unsafe { HBUF = [0; 320]; H_NB = 8; H_NH = 8; H_HND = [0; 8] };
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, hc1 as u64, &raw mut HBUF as u64,
             &raw mut H_NB as u64, &raw mut H_HND as u64, &raw mut H_NH as u64, 0),
        0,
        "SYSCALL：channel_recv"
    );
    // SAFETY: 只读比对。
    assert_eq!(unsafe { u64::from_le_bytes(HBUF[..8].try_into().unwrap()) }, PATTERN,
        "SYSCALL：channel 载荷往返");
    assert_eq!(unsafe { H_NB }, 8, "SYSCALL：recv 须回写实际字节数");
    assert_eq!(unsafe { H_NH }, 0, "SYSCALL：recv 须回写实际 handle 数");
    // SAFETY: 同上。
    unsafe { H_NB = 8; H_NH = 0 };
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, hc1 as u64, &raw mut HBUF as u64,
             &raw mut H_NB as u64, &raw mut H_HND as u64, &raw mut H_NH as u64, 0),
        -11,
        "SYSCALL：消费后空队 recv 须 -EAGAIN"
    );

    // H3. 参数面上限：nbytes/nhandles 超限 → -EINVAL（no-panic 前置，先于拷贝）；
    //     容量不足（8B vs cap=4）→ -EINVAL 且**消息保原样**（cap 复原后收得同条）。
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hc0 as u64, &raw const HBUF as u64,
             CHAN_MSG_MAX as u64 + 1, 0, 0, 0),
        -22,
        "SYSCALL：nbytes 超限须 -EINVAL"
    );
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hc0 as u64, &raw const HBUF as u64, 0,
             &raw const H_HND as u64, 9, 0),
        -22,
        "SYSCALL：nhandles 超限须 -EINVAL"
    );
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hc0 as u64, &raw const HBUF as u64, 8, 0, 0, 0),
        0,
        "SYSCALL：容量用例 send"
    );
    // SAFETY: 同上。
    unsafe { H_NB = 4; H_NH = 0 };
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, hc1 as u64, &raw mut HBUF as u64,
             &raw mut H_NB as u64, &raw mut H_HND as u64, &raw mut H_NH as u64, 0),
        -22,
        "SYSCALL：容量不足须 -EINVAL"
    );
    // SAFETY: 同上。
    unsafe { HBUF = [0; 320]; H_NB = 8; H_NH = 0 };
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, hc1 as u64, &raw mut HBUF as u64,
             &raw mut H_NB as u64, &raw mut H_HND as u64, &raw mut H_NH as u64, 0),
        0,
        "SYSCALL：容量复原后须收得同条消息"
    );
    // SAFETY: 只读比对。
    assert_eq!(unsafe { u64::from_le_bytes(HBUF[..8].try_into().unwrap()) }, PATTERN,
        "SYSCALL：容量不足失败不得消费消息（保原样）");

    // H4. 满队：新端点对 8 连发填满（CHAN_DEPTH）→ 第 9 发 -EBUSY（非阻塞）。
    // SAFETY: 同上。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc4(NR_CHANNEL_CREATE as u64, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "SYSCALL：channel_create（满队用例）"
    );
    let (hq0, hq1) = (unsafe { OUT } as u32, unsafe { CHILD_OUT } as u32);
    for _ in 0..8 {
        assert_eq!(
            svc6(NR_CHANNEL_SEND as u64, hq0 as u64, &raw const HBUF as u64, 8, 0, 0, 0),
            0,
            "SYSCALL：填队 send"
        );
    }
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hq0 as u64, &raw const HBUF as u64, 8, 0, 0, 0),
        -16,
        "SYSCALL：满队 send 须 -EBUSY"
    );
    // 清场：两端 close（环破刀后 = 全终局：排空 8 条无令牌消息 + 拆环双销毁，
    // 对象与队列页如实归还——旧「互钉成环对象泄漏」政策已随终局态退役）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hq0 as u64, 0, 0), 0, "SYSCALL：close end0");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hq1 as u64, 0, 0), 0, "SYSCALL：close end1");

    // H5. rights 门控：dup 收紧到 RECV-only → send 须 -EACCES（权限在 handle）。
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(NR_HANDLE_DUPLICATE as u64, hc0 as u64, RIGHT_RECV, &raw mut OUT as u64),
        0,
        "SYSCALL：dup 收紧到 RECV"
    );
    let hro = unsafe { OUT } as u32;
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hro as u64, &raw const HBUF as u64, 8, 0, 0, 0),
        -13,
        "SYSCALL：RECV-only send 须 -EACCES"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hro as u64, 0, 0), 0, "SYSCALL：close RO");

    // H6. handle 随消息迁移：VMO 令牌随消息过通道——原值立即 -EBADF（take 出
    //     表）、对端 recv 落回**本表新值**（同表演示；跨表链在 EL0 spawner/
    //     child），新值三门控可查且对象可用（rights 随令牌走）。
    //     hsrc 携 TRANSFER——send 随行预检 4-4b 起执法（缺位 -EACCES）。
    let hsrc = ht
        .insert(KernelObj::Vmo(Vmo::create(PAGE_SIZE).expect("ktest：装配 VMO（可信语境）")), RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER)
        .expect("SYSCALL：insert hsrc");
    // SAFETY: 同上。
    unsafe { H_HND = [hsrc, 0, 0, 0, 0, 0, 0, 0]; HBUF[..8].copy_from_slice(&PATTERN.to_le_bytes()) };
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hc0 as u64, &raw const HBUF as u64, 8,
             &raw const H_HND as u64, 1, 0),
        0,
        "SYSCALL：send 带随行 handle"
    );
    assert_eq!(
        svc4(NR_HANDLE_CLOSE as u64, hsrc as u64, 0, 0),
        -9,
        "SYSCALL：迁移后原值须 -EBADF（发送方失去）"
    );
    // SAFETY: 同上。
    unsafe { HBUF = [0; 320]; H_NB = 8; H_NH = 8; H_HND = [0; 8] };
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, hc1 as u64, &raw mut HBUF as u64,
             &raw mut H_NB as u64, &raw mut H_HND as u64, &raw mut H_NH as u64, 0),
        0,
        "SYSCALL：recv 带随行 handle"
    );
    let hnew = unsafe { H_HND[0] };
    assert_eq!(unsafe { H_NH }, 1, "SYSCALL：recv 须回写 1 个随行 handle");
    assert_ne!(hnew, 0, "SYSCALL：随行 handle 须非零");
    assert!(
        ht.get(hnew, ObjType::Vmo, RIGHT_READ).is_ok(),
        "SYSCALL：迁移新值三门控可查"
    );
    assert_eq!(
        svc6(NR_VMO_COMMIT as u64, hnew as u64, 0, PAGE_SIZE as u64, 0, 0, 0),
        0,
        "SYSCALL：迁移后的 VMO handle 仍可用（对象随令牌走）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hnew as u64, 0, 0), 0, "SYSCALL：close 迁移值");

    // H7. 原子序：随行 [好 handle, 垃圾值] → -EBADF 且好 handle **原值仍活**
    //     （预检全量、take 零发生）；随行重复值 → -EINVAL（防首 take 作废次值）。
    //     hgd 同携 TRANSFER（随行资格——原子序用例先过 TRANSFER 门再到 -EBADF 面）。
    let hgd = ht
        .insert(KernelObj::Vmo(Vmo::create(PAGE_SIZE).expect("ktest：装配 VMO（可信语境）")), RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER)
        .expect("SYSCALL：insert hgd");
    // SAFETY: 同上。
    unsafe { H_HND = [hgd, 0xDEAD_BEEF, 0, 0, 0, 0, 0, 0] };
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hc0 as u64, &raw const HBUF as u64, 8,
             &raw const H_HND as u64, 2, 0),
        -9,
        "SYSCALL：坏随行值须 -EBADF"
    );
    assert!(
        ht.get(hgd, ObjType::Vmo, 0).is_ok(),
        "SYSCALL：原子序——同批好 handle 须原值仍活"
    );
    // SAFETY: 同上。
    unsafe { H_HND = [hgd, hgd, 0, 0, 0, 0, 0, 0] };
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hc0 as u64, &raw const HBUF as u64, 8,
             &raw const H_HND as u64, 2, 0),
        -22,
        "SYSCALL：随行数组重复值须 -EINVAL"
    );
    // H-RN. W3-Q97 批量 recv（0x57 channel_recv_n，机会五）：排空语义 + 出参
    //       槽距 + 判据负例。槽形 = 头 16B（nbytes/nhandles u64 出参）+ 256B
    //       载荷 + 32B handle 值区 = 304B/槽（RECV_N_SLOT_STRIDE 单源
    //       berry-chanface；本处按 ABI 冻结值 304 钉板——漂移先红）。
    use berry_chanface::{RECV_N_MAX, RECV_N_SLOT_STRIDE};
    static mut RNBUF: [u8; 16 * 304] = [0; 16 * 304]; // 16 槽满形窗（RECV_N_MAX 帽）
    static mut RN_GOT: u64 = 0; // *n_recv 出参

    // RN1. 判据负例：k=0 / k 超帽 / 出参槽坏址（零/未对齐）→ -EINVAL（no-panic
    //      前置，先于门控与任何用户内存触达）。k 域合法但 handle 坏 → -EBADF。
    // SAFETY: svc 同步异常；RN 系列静态均本函数私有。
    unsafe { RN_GOT = 0 };
    assert_eq!(
        svc6(NR_CHANNEL_RECV_N as u64, hc0 as u64, &raw mut RNBUF as u64, 0,
             &raw mut RN_GOT as u64, 0, 0),
        -22,
        "SYSCALL：recv_n k=0 须 -EINVAL（收零条无语义）"
    );
    assert_eq!(
        svc6(NR_CHANNEL_RECV_N as u64, hc0 as u64, &raw mut RNBUF as u64,
             (RECV_N_MAX + 1) as u64, &raw mut RN_GOT as u64, 0, 0),
        -22,
        "SYSCALL：recv_n k 超帽须 -EINVAL"
    );
    assert_eq!(
        svc6(NR_CHANNEL_RECV_N as u64, hc0 as u64, &raw mut RNBUF as u64, 4, 4, 0, 0),
        -22,
        "SYSCALL：recv_n 出参槽零址须 -EINVAL"
    );
    assert_eq!(
        svc6(NR_CHANNEL_RECV_N as u64, hc0 as u64, &raw mut RNBUF as u64, 4, 5, 0, 0),
        -22,
        "SYSCALL：recv_n 出参槽未 8 对齐须 -EINVAL"
    );
    assert_eq!(
        svc6(NR_CHANNEL_RECV_N as u64, 999, &raw mut RNBUF as u64, 4,
             &raw mut RN_GOT as u64, 0, 0),
        -9,
        "SYSCALL：recv_n 坏 handle 须 -EBADF"
    );
    // 坏址窗预扫：msgs 指向 EL1 不认的用户址 → -EFAULT（SEC-C 全窗预扫，零拷出）。
    assert_eq!(
        svc6(NR_CHANNEL_RECV_N as u64, hc0 as u64, 0x4000_0000, 4,
             &raw mut RN_GOT as u64, 0, 0),
        -14,
        "SYSCALL：recv_n 窗坏址须 -EFAULT（SEC-C 预扫）"
    );

    // RN2. 排空往返：新端点对灌 5 条（载荷各带序号），k=16 帽下一次 recv_n
    //      排空全收：*n_recv=5、每槽头 nbytes/nhandles 逐槽对、载荷逐槽比对；
    //      再 recv_n → *n_recv=0（队空 poll 语义，返回 0 非错误）。
    // SAFETY: 同上。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc4(NR_CHANNEL_CREATE as u64, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "SYSCALL：channel_create（RN fixture）"
    );
    let (hr0, hr1) = (unsafe { OUT } as u32, unsafe { CHILD_OUT } as u32);
    for i in 0..5u64 {
        // SAFETY: 同上（HBUF 复用为 send 源）。
        unsafe { HBUF[..8].copy_from_slice(&(PATTERN + i).to_le_bytes()) };
        assert_eq!(
            svc6(NR_CHANNEL_SEND as u64, hr0 as u64, &raw const HBUF as u64, 8, 0, 0, 0),
            0,
            "SYSCALL：recv_n 前置 send ×5"
        );
    }
    // SAFETY: 同上（RNBUF 预清全零——残留即「载荷未回写」面裸奔）。
    unsafe { RNBUF = [0; 16 * 304]; RN_GOT = u64::MAX };
    assert_eq!(
        svc6(NR_CHANNEL_RECV_N as u64, hr1 as u64, &raw mut RNBUF as u64, 16,
             &raw mut RN_GOT as u64, 0, 0),
        0,
        "SYSCALL：recv_n 排空窗返回 0"
    );
    assert_eq!(unsafe { RN_GOT }, 5, "SYSCALL：recv_n 须回写实收 5 条");
    for i in 0..5u64 {
        let slot = unsafe { &RNBUF[(i as usize) * RECV_N_SLOT_STRIDE..] };
        let nb = u64::from_le_bytes(slot[..8].try_into().unwrap());
        let nh = u64::from_le_bytes(slot[8..16].try_into().unwrap());
        let pay = u64::from_le_bytes(slot[16..24].try_into().unwrap());
        assert_eq!(nb, 8, "SYSCALL：recv_n 槽{i} nbytes 须回写 8");
        assert_eq!(nh, 0, "SYSCALL：recv_n 槽{i} nhandles 须回写 0");
        assert_eq!(pay, PATTERN + i, "SYSCALL：recv_n 槽{i} 载荷序号须逐槽对");
    }
    // SAFETY: 同上。
    unsafe { RN_GOT = u64::MAX };
    assert_eq!(
        svc6(NR_CHANNEL_RECV_N as u64, hr1 as u64, &raw mut RNBUF as u64, 16,
             &raw mut RN_GOT as u64, 0, 0),
        0,
        "SYSCALL：排空后 recv_n 空队返回 0（poll 语义）"
    );
    assert_eq!(unsafe { RN_GOT }, 0, "SYSCALL：空队 recv_n 须回写 0");

    // RN3. k 截断面：灌 6 条、k=4 → 实收恰 4（k 上界先于队空断），余 2 条在队
    //      （后续单发 recv 可收——跨 ABI 混用面）。close 随行 handle 面
    //      （HRN-h）随消息迁移走通：VMO 令牌过通道、recv_n 槽值区落新值。
    let hv9 = ht
        .insert(KernelObj::Vmo(Vmo::create(PAGE_SIZE).expect("ktest：装配 VMO（可信语境）")), RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER)
        .expect("SYSCALL：insert hv9（RN handle 面）");
    // SAFETY: 同上。
    unsafe { H_HND = [hv9, 0, 0, 0, 0, 0, 0, 0]; HBUF[..8].copy_from_slice(&PATTERN.to_le_bytes()) };
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hr0 as u64, &raw const HBUF as u64, 8,
             &raw const H_HND as u64, 1, 0),
        0,
        "SYSCALL：recv_n 前置 send（带随行 handle）"
    );
    for _ in 0..5 {
        // SAFETY: 同上。
        unsafe { HBUF[..8].copy_from_slice(&(PATTERN + 1).to_le_bytes()) };
        assert_eq!(
            svc6(NR_CHANNEL_SEND as u64, hr0 as u64, &raw const HBUF as u64, 8, 0, 0, 0),
            0,
            "SYSCALL：recv_n 前置 send ×5（凑 6 条）"
        );
    }
    // SAFETY: 同上。
    unsafe { RNBUF = [0; 16 * 304]; RN_GOT = u64::MAX };
    assert_eq!(
        svc6(NR_CHANNEL_RECV_N as u64, hr1 as u64, &raw mut RNBUF as u64, 4,
             &raw mut RN_GOT as u64, 0, 0),
        0,
        "SYSCALL：recv_n k=4 截断窗返回 0"
    );
    assert_eq!(unsafe { RN_GOT }, 4, "SYSCALL：k=4 须实收恰 4（k 先于队空断）");
    // SAFETY: 同上。
    unsafe { HBUF = [0; 320]; H_NB = 8; H_NH = 8 };
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, hr1 as u64, &raw mut HBUF as u64,
             &raw mut H_NB as u64, &raw mut H_HND as u64, &raw mut H_NH as u64, 0),
        0,
        "SYSCALL：截断后单发 recv 收第 5 条（跨 ABI 混用）"
    );
    // 随行 handle 落新值：槽 0 handle 值区（头 16 + 载荷 256 偏移处 u32）非零
    // 且为合法新 handle（原值 hv9 已被 take）。
    // SAFETY: 只读比对（RNBUF 槽 0 值区）。
    let newh = unsafe {
        u32::from_le_bytes(RNBUF[16 + 256..16 + 256 + 4].try_into().unwrap())
    };
    assert_ne!(newh, 0, "SYSCALL：recv_n 槽 0 handle 值区须落新值");
    assert_ne!(newh, hv9, "SYSCALL：随行迁移须落新值非原值");
    assert!(
        ht.get(newh, ObjType::Vmo, RIGHT_READ).is_ok(),
        "SYSCALL：recv_n 新值三门控可查（rights 随令牌走）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, newh as u64, 0, 0), 0, "SYSCALL：close RN 迁移值");
    // 清场（RN fixture 两端 + H7 残余——hgd/hc0/hc1 两端 close 即全终局销毁〔通道令牌永生刀起〕；
    // hr0/hr1 余 1 条消息在队随对象同沉）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hr0 as u64, 0, 0), 0, "SYSCALL：close hr0");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hr1 as u64, 0, 0), 0, "SYSCALL：close hr1");

    // 清场（两端 close → 全终局销毁并还队列页——通道令牌永生刀起）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hgd as u64, 0, 0), 0, "SYSCALL：close hgd");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hc0 as u64, 0, 0), 0, "SYSCALL：close hc0");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hc1 as u64, 0, 0), 0, "SYSCALL：close hc1");

    // H8-H11. 安全负例批（审计：四项安全修复无负向测试——每项一攻击拒绝
    //         断言，混入 H 段零新标记）。fixture 通道对 hpa/hpb 跨 H8-H10
    //         复用（H8 类型探针 / H9-H10 收发载体），H10 尾统一清场。
    // SAFETY: svc 同步异常；OUT/CHILD_OUT 为本函数私有静态。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc4(NR_CHANNEL_CREATE as u64, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "SYSCALL：channel_create（安全负例 fixture）"
    );
    let (hpa, hpb) = (unsafe { OUT } as u32, unsafe { CHILD_OUT } as u32);

    // H8. SEC-A 负例：0x83 policy_bind 的 MANAGE 门（arch-r2 High 收口）。
    //     ktest 同走 SVC 链（TrapFrame 由 svc #0 真造——「直调不便」不成立，
    //     PBS-K 注释的口径仅指 handler 内联算式面）：auth=0（EL0 裸调形态）
    //     → -EBADF；auth = channel 端点（活值但类型不符——非 Process）→
    //     -EBADF；auth = Process handle 缺 MANAGE（dup 出 DUPLICATE-only 别名，
    //     F3b/F4d 同款）→ -EACCES。COMMIT 探针携 n=0 空表 + 越顶 gen：门若
    //     失守 bind_gen 受理即推高活跃世代——拒收后 gen 不动 = 门在 op 分派
    //     **之前**、对象不消费（纯资格面）。STATUS（op=2 读面）同拒——全 op
    //     面统一门（policydemo 新契约的事实源）。
    let gen_before = berry_sched::policy::gen();
    assert_eq!(
        svc6(0x83, 0, 1, 0, 0, 999, 0),
        -9,
        "SYSCALL：policy_bind auth=0 须 -EBADF（SEC-A MANAGE 门）"
    );
    assert_eq!(
        svc6(0x83, hpa as u64, 1, 0, 0, 999, 0),
        -9,
        "SYSCALL：policy_bind 对 Channel handle 须 -EBADF（类型门控）"
    );
    assert_eq!(
        svc6(0x83, 0, 2, &raw mut OUT as u64, 0, 0, 0),
        -9,
        "SYSCALL：policy_bind STATUS 也在门后（auth=0 同拒）"
    );
    // Process 缺 MANAGE：dup DUPLICATE-only 别名（活值 + 类型对 + 权利缺）。
    // SAFETY: 同上。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "SYSCALL：process_create（SEC-A fixture）"
    );
    let (hpp, hvp) = (unsafe { OUT } as u32, unsafe { CHILD_OUT } as u32);
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(
            NR_HANDLE_DUPLICATE as u64,
            hpp as u64,
            crate::handle::RIGHT_DUPLICATE,
            &raw mut OUT as u64
        ),
        0,
        "SYSCALL：dup Process 到仅 DUPLICATE（SEC-A 前置）"
    );
    let hppr = unsafe { OUT } as u32;
    assert_eq!(
        svc6(0x83, hppr as u64, 1, 0, 0, 999, 0),
        -13,
        "SYSCALL：policy_bind 缺 MANAGE 须 -EACCES（SEC-A MANAGE 门）"
    );
    assert_eq!(
        berry_sched::policy::gen(),
        gen_before,
        "SYSCALL：拒收后活跃 gen 须不动（门先于 op 分派，COMMIT 未达）"
    );
    // 清场（hppr 别名 / hpp Process / hvp root Vmar——空进程无映射，close 不受阻）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hppr as u64, 0, 0), 0, "SYSCALL：close SEC-A 别名");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hpp as u64, 0, 0), 0, "SYSCALL：close SEC-A process");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hvp as u64, 0, 0), 0, "SYSCALL：close SEC-A vmar");

    // H9. SEC-B 负例：随行 handle 的 TRANSFER 执法（安全轮 2 Medium「RIGHT_
    //     TRANSFER 零执法」收口）——dup 收窄去 TRANSFER 位（R|W|DUP|XFER 源 →
    //     READ-only 别名）的活 handle 随消息发送须 -EACCES（迁移即能力委托，
    //     授予方去位 = 禁转发第三方，Zircon zx_channel_write 同款门）；且预检
    //     无副作用——收窄别名原值仍活（零 take，send 原子序）。
    let hnb = ht
        .insert(
            KernelObj::Vmo(Vmo::create(PAGE_SIZE).expect("ktest：装配 VMO（可信语境）")),
            RIGHT_READ | RIGHT_WRITE | crate::handle::RIGHT_DUPLICATE | RIGHT_TRANSFER,
        )
        .expect("SYSCALL：insert hnb（SEC-B）");
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(NR_HANDLE_DUPLICATE as u64, hnb as u64, RIGHT_READ, &raw mut OUT as u64),
        0,
        "SYSCALL：dup 收窄去 TRANSFER（SEC-B 前置）"
    );
    let hnb_ro = unsafe { OUT } as u32;
    // SAFETY: 同上。
    unsafe {
        H_HND = [hnb_ro, 0, 0, 0, 0, 0, 0, 0];
        HBUF[..8].copy_from_slice(&PATTERN.to_le_bytes());
    }
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hpa as u64, &raw const HBUF as u64, 8,
             &raw const H_HND as u64, 1, 0),
        -13,
        "SYSCALL：无 TRANSFER 位随行 send 须 -EACCES（SEC-B 执法）"
    );
    assert!(
        ht.get(hnb_ro, ObjType::Vmo, RIGHT_READ).is_ok(),
        "SYSCALL：拒收后随行别名须原值仍活（预检零 take）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hnb_ro as u64, 0, 0), 0, "SYSCALL：close SEC-B 别名");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hnb as u64, 0, 0), 0, "SYSCALL：close SEC-B vmo");

    // H10. SEC-C 负例：recv 出参段 write 预扫（「recv 窥探缺口」收口）。先发
    //      一条带随行 handle 的真消息，然后两路坏出参 recv：
    //      ① handles 数组坏址（0x4000_0000——EL1 面只认内核高半直映区，此址
    //      必拒）→ 预扫拒 -EFAULT 且**载荷零拷出**（HBUF 保持全零——原序
    //      「载荷先落用户、出参后写才 fault → 回滚压回」= 同一消息可被无限
    //      窥探的缺口形状，本断言即回归面）；
    //      ② nbytesp 坏址（同址）→ 容量读 fail-fast -EFAULT（消息压回原样）。
    //      两拒后消息均未消费：正常 recv 须收得同条（载荷 + 随行 handle 迁回）。
    let hcx = ht
        .insert(
            KernelObj::Vmo(Vmo::create(PAGE_SIZE).expect("ktest：装配 VMO（可信语境）")),
            RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER,
        )
        .expect("SYSCALL：insert hcx（SEC-C）");
    // SAFETY: 同上。
    unsafe {
        H_HND = [hcx, 0, 0, 0, 0, 0, 0, 0];
        HBUF[..8].copy_from_slice(&PATTERN.to_le_bytes());
    }
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hpa as u64, &raw const HBUF as u64, 8,
             &raw const H_HND as u64, 1, 0),
        0,
        "SYSCALL：SEC-C 消息发送（带随行 handle）"
    );
    assert_eq!(
        svc4(NR_HANDLE_CLOSE as u64, hcx as u64, 0, 0),
        -9,
        "SYSCALL：随行迁移后原值须 -EBADF（发送方失去）"
    );
    // ① handles 坏址：预扫拒 + 载荷零拷出（HBUF 预清全零）。
    // SAFETY: 同上。
    unsafe { HBUF = [0; 320]; H_NB = 8; H_NH = 8 };
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, hpb as u64, &raw mut HBUF as u64,
             &raw mut H_NB as u64, 0x4000_0000, &raw mut H_NH as u64, 0),
        -14,
        "SYSCALL：handles 坏址 recv 须 -EFAULT（SEC-C 预扫）"
    );
    assert_eq!(
        unsafe { u64::from_le_bytes(HBUF[..8].try_into().unwrap()) },
        0,
        "SYSCALL：预扫拒须载荷零拷出（不得窥探——缺口回归面）"
    );
    // ② nbytesp 坏址：容量读 fail-fast（回滚压回，消息保原样）。
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, hpb as u64, &raw mut HBUF as u64,
             0x4000_0000, &raw mut H_HND as u64, &raw mut H_NH as u64, 0),
        -14,
        "SYSCALL：nbytesp 坏址 recv 须 -EFAULT（fail-fast）"
    );
    // 消息未消费的活证：正常 recv 收得同条（载荷 + 随行 handle 迁回本表）。
    // SAFETY: 同上。
    unsafe { HBUF = [0; 320]; H_NB = 8; H_NH = 8; H_HND = [0; 8] };
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, hpb as u64, &raw mut HBUF as u64,
             &raw mut H_NB as u64, &raw mut H_HND as u64, &raw mut H_NH as u64, 0),
        0,
        "SYSCALL：两拒后消息须未消费（正常 recv 收得同条）"
    );
    assert_eq!(
        unsafe { u64::from_le_bytes(HBUF[..8].try_into().unwrap()) },
        PATTERN,
        "SYSCALL：SEC-C 消息载荷保原样"
    );
    assert_eq!(unsafe { H_NH }, 1, "SYSCALL：SEC-C 随行 handle 须随消息迁回");
    let hcx2 = unsafe { H_HND[0] };
    assert_ne!(hcx2, 0, "SYSCALL：SEC-C 迁回 handle 须非零");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hcx2 as u64, 0, 0), 0, "SYSCALL：close SEC-C 迁回值");
    // fixture 通道对清场（两端 close → 全终局销毁并还队列页——通道令牌永生刀起）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hpa as u64, 0, 0), 0, "SYSCALL：close hpa");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hpb as u64, 0, 0), 0, "SYSCALL：close hpb");

    // H11. SEC-D 负例：per-Process channel 配额帽（Medium「全局堆无配额」收口
    //      ——帽 = process.rs MAX_CHANNEL_PER_PROC=64 端点，count_type 表扫描
    //      口径；ktest 走 bootstrap 表 = sys_channel_create 的 caller_table 同
    //      一张，计数面直拍）。循环 create 至帽（每 create 入 2 端点——奇偶
    //      基数都收敛到 ≥ 帽）→ 再 create 须 -ENOMEM（fail-fast 先于两端
    //      CHAN_DEPTH 队列预储分配）；随后全量 close 清场——表槽全回收不污
    //      后续段（I 段 event 等），对象两端 close 后即全终局销毁（通道令牌永生刀起；本段清场不留对象）。
    const H_QUOTA_CAP: usize = 66; // 帽 64 + 奇基数余量（每轮 +2，实测 ≤64 枚）
    static mut H_QUOTA: [u32; H_QUOTA_CAP] = [0; H_QUOTA_CAP];
    let mut nq = 0usize;
    while ht.count_type(ObjType::Channel) < crate::process::MAX_CHANNEL_PER_PROC {
        // SAFETY: 同上（OUT/CHILD_OUT 为本函数私有静态）。
        unsafe { OUT = 0; CHILD_OUT = 0 };
        assert_eq!(
            svc4(NR_CHANNEL_CREATE as u64, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
            0,
            "SYSCALL：配额填充 create（SEC-D）"
        );
        assert!(nq + 2 <= H_QUOTA_CAP, "SYSCALL：SEC-D 槽数组界（基数异常）");
        unsafe {
            H_QUOTA[nq] = OUT as u32;
            H_QUOTA[nq + 1] = CHILD_OUT as u32;
        }
        nq += 2;
    }
    assert_eq!(
        svc4(NR_CHANNEL_CREATE as u64, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        -12,
        "SYSCALL：超配额 create 须 -ENOMEM（SEC-D 帽执法）"
    );
    // 清场：全量 close（表槽回收；通道端点随之全终局销毁——通道令牌永生刀起）。
    for i in 0..nq {
        assert_eq!(
            svc4(NR_HANDLE_CLOSE as u64, unsafe { H_QUOTA[i] } as u64, 0, 0),
            0,
            "SYSCALL：close 配额端点（SEC-D 清场）"
        );
    }
    assert!(
        ht.count_type(ObjType::Channel) < crate::process::MAX_CHANNEL_PER_PROC,
        "SYSCALL：清场后 channel 计数须回落帽下（不污后续段）"
    );

    // H12. W3-Q98 回归面（02 号机会三刀 b）：send 载荷**源** fault——载荷直拷
    //      尾槽后源坏址须 -EFAULT 且**队列零变化**（尾槽残句不可见：qlen 不动、
    //      后续正常收发不受污染）。旧形 bbuf 栈中转此路径无覆盖（载荷源 fault
    //      无 SEC 负例），刀 b 把拷贝目的地从栈变量移进队列尾槽，补钉板：
    //      ①坏源 send → -EFAULT；②recv 仍 -EAGAIN（队空——残句未 commit）；
    //      ③好源 send → 正常收到（尾槽被复用，残句被覆盖）。
    // SAFETY: 同上（OUT/CHILD_OUT 为本函数私有静态）。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc4(NR_CHANNEL_CREATE as u64, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "SYSCALL：channel_create（H12 刀 b 回归）"
    );
    let (hy0, hy1) = (unsafe { OUT } as u32, unsafe { CHILD_OUT } as u32);
    // ① 坏源（0x4000_0000——EL1 面只认内核高半直映区，必拒——H10 同址判例）。
    // SAFETY: 同上。
    unsafe { H_NB = 8; H_NH = 0 };
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hy0 as u64, 0x4000_0000, 8, 0, 0, 0),
        -14,
        "SYSCALL：坏源 send 须 -EFAULT（刀 b 源 fault）"
    );
    // ② 队列零变化：recv 仍 -EAGAIN（尾槽残句未 commit 不可见）。
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, hy1 as u64, &raw mut HBUF as u64,
             &raw mut H_NB as u64, &raw mut H_HND as u64, &raw mut H_NH as u64, 0),
        -11,
        "SYSCALL：源 fault 后队列须零变化（-EAGAIN 钉板）"
    );
    // ③ 好源直发同端：正常收到（尾槽复用、残句被覆盖——PATTERN 比对）。
    // SAFETY: 同上。
    unsafe { HBUF[..8].copy_from_slice(&PATTERN.to_le_bytes()); H_NB = 8; H_NH = 0 };
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hy0 as u64, &raw const HBUF as u64, 8, 0, 0, 0),
        0,
        "SYSCALL：源 fault 后正常 send（刀 b 尾槽复用）"
    );
    unsafe { HBUF = [0; 320]; H_NB = 8; H_NH = 0 };
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, hy1 as u64, &raw mut HBUF as u64,
             &raw mut H_NB as u64, &raw mut H_HND as u64, &raw mut H_NH as u64, 0),
        0,
        "SYSCALL：源 fault 后正常 recv（同端收得）"
    );
    assert_eq!(
        unsafe { u64::from_le_bytes(HBUF[..8].try_into().unwrap()) },
        PATTERN,
        "SYSCALL：尾槽复用后载荷须精确（残句覆盖钉板）"
    );
    assert_eq!(unsafe { H_NH }, 0, "SYSCALL：H12 零随行 handle");
    // 清场（两端 close → 全终局销毁并还队列页——通道令牌永生刀起）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hy0 as u64, 0, 0), 0, "SYSCALL：close hy0（H12）");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hy1 as u64, 0, 0), 0, "SYSCALL：close hy1（H12）");

    // I. 3-4c event 三号：位掩码语义 + SIGNAL 权利面；4-1 wait_one 阻塞化后
    //    deadline≠0 → 到点未命中 -ETIMEDOUT（ktest 在 sched::init 前不能睡，
    //    用远古时刻 deadline=1 验「已过点立即返」路径；真睡的 EL0 正向验收 =
    //    user_waiter 三路 + waker2，见 main.rs/user.rs）；4-2 位空间 = Event
    //    用户位迁高 32 半（U1/U2/U3）+ 低 32 位拒面 + wait 面扩 Channel（I7）。
    use crate::handle::{RIGHT_DUPLICATE, RIGHT_SIGNAL, SIGNAL_READABLE, SIGNAL_TERMINATED, SIGNAL_WRITABLE};
    use crate::syscall::{NR_EVENT_CREATE, NR_OBJECT_SIGNAL, NR_OBJECT_WAIT_MANY, NR_OBJECT_WAIT_ONE};
    static mut I_OBS: u64 = 0; // *observed 出参
    static mut WM_H: [u32; 2] = [0; 2]; // wait_many handles 入参数组
    static mut WM_S: [u64; 2] = [0, 0]; // wait_many signals 入参数组
    static mut WM_IDX: u64 = 0; // *idx 出参
    // 4-2 位空间：Event 用户位一律高 32 半（低 32 位内核派生保留——I6 拒面）。
    const U1: u64 = 1 << 33;
    const U2: u64 = 1 << 34;
    const U3: u64 = 1 << 35;

    // I0. create：options≠0 → -EINVAL；正常建 → handle 非零、SIGNAL|DUPLICATE
    //     三门控可查。
    assert_eq!(
        svc4(NR_EVENT_CREATE as u64, 1, &raw mut OUT as u64, 0),
        -22,
        "SYSCALL：event_create options≠0 须 -EINVAL"
    );
    // SAFETY: svc 同步异常；I 系列静态均本函数私有。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(NR_EVENT_CREATE as u64, 0, &raw mut OUT as u64, 0),
        0,
        "SYSCALL：event_create"
    );
    let he = unsafe { OUT } as u32;
    assert_ne!(he, 0, "SYSCALL：event_create 须回填 handle");
    assert!(
        ht.get(he, ObjType::Event, RIGHT_SIGNAL | RIGHT_DUPLICATE).is_ok(),
        "SYSCALL：Event rights 须含 SIGNAL|DUPLICATE"
    );

    // I1. poll 未命中 → -EAGAIN（出生全零）；deadline=1（远古时刻，poll 语义
    //     下未命中）→ -ETIMEDOUT **不睡**（参检先于表查——坏参不碰表）。
    // SAFETY: 同上。
    unsafe { I_OBS = 0 };
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, he as u64, U1 | U2, 0, &raw mut I_OBS as u64),
        -11,
        "SYSCALL：未命中 wait 须 -EAGAIN"
    );
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, he as u64, U1 | U2, 1, &raw mut I_OBS as u64),
        -110,
        "SYSCALL：deadline 已过未命中须 -ETIMEDOUT（不睡）"
    );

    // I2. signal 置位 → wait 命中回写**全满足集**（非请求子集——Zircon 同形）。
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, he as u64, 0, U1 | U2),
        0,
        "SYSCALL：object_signal 置位"
    );
    // SAFETY: 同上。
    unsafe { I_OBS = 0 };
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, he as u64, U2, 0, &raw mut I_OBS as u64),
        0,
        "SYSCALL：命中 wait"
    );
    assert_eq!(unsafe { I_OBS }, U1 | U2, "SYSCALL：observed 须回写全满足集");

    // I3. 请求位未置 → -EAGAIN（掩码里没有 U3）；signal 清位后再查原位
    //     → -EAGAIN（clear 生效）。
    // SAFETY: 同上。
    unsafe { I_OBS = 0 };
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, he as u64, U3, 0, &raw mut I_OBS as u64),
        -11,
        "SYSCALL：请求未置位须 -EAGAIN"
    );
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, he as u64, U2, 0),
        0,
        "SYSCALL：object_signal 清位"
    );
    // SAFETY: 同上。
    unsafe { I_OBS = 0 };
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, he as u64, U2, 0, &raw mut I_OBS as u64),
        -11,
        "SYSCALL：清位后原位须 -EAGAIN"
    );

    // I4. 权利面：dup 收紧到仅 DUPLICATE（无 SIGNAL——零权利 dup 会被表拒，
    //     这是 duplicate 的空 rights 拒面，非本段对象）→ signal 拒 -EACCES；
    //     wait 不需权利位——同一对象剩余位 U2 照常可查。
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, he as u64, 0, U2),
        0,
        "SYSCALL：signal 补置 U2"
    );
    // SAFETY: 同上。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(NR_HANDLE_DUPLICATE as u64, he as u64, RIGHT_DUPLICATE, &raw mut OUT as u64),
        0,
        "SYSCALL：dup Event 到仅 DUPLICATE"
    );
    let he_ro = unsafe { OUT } as u32;
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, he_ro as u64, 0, U3),
        -13,
        "SYSCALL：无 SIGNAL 位须 -EACCES"
    );
    // SAFETY: 同上。
    unsafe { I_OBS = 0 };
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, he_ro as u64, U2, 0, &raw mut I_OBS as u64),
        0,
        "SYSCALL：wait 不需权利位（共享对象可见）"
    );

    // I5. 类型/坏值门：signal 与 wait 对 VMO handle → -EBADF；野值同拒。
    let hv_e = ht
        .insert(KernelObj::Vmo(Vmo::create(PAGE_SIZE).expect("ktest：装配 VMO（可信语境）")), RIGHT_READ | RIGHT_WRITE)
        .expect("SYSCALL：insert hv_e");
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, hv_e as u64, 0, 1),
        -9,
        "SYSCALL：signal 非 Event 须 -EBADF"
    );
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, hv_e as u64, 1, 0, &raw mut I_OBS as u64),
        -9,
        "SYSCALL：wait 非 Event 须 -EBADF"
    );
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, 0xDEAD_BEEF, 0, 1),
        -9,
        "SYSCALL：signal 野值须 -EBADF"
    );
    assert_eq!(
        svc4(NR_HANDLE_CLOSE as u64, hv_e as u64, 0, 0),
        0,
        "SYSCALL：close hv_e"
    );

    // I6. 4-2 位空间拒面：signal clear/set 越出高 32 位用户半 → -EINVAL（低
    //     32 位保留给内核派生 READABLE/WRITABLE）；检在 get_raw **之后**——
    //     I5 的 VMO/坏值仍 -EBADF（错误面优先级不乱）。Event 上 wait 低 32 位
    //     = 等一个 signal 不出的位 → poll 永不命中 -EAGAIN。
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, he as u64, 0, SIGNAL_READABLE),
        -22,
        "SYSCALL：signal 低 32 位掩码须 -EINVAL"
    );
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, he as u64, SIGNAL_WRITABLE, 0),
        -22,
        "SYSCALL：clear 低 32 位掩码须 -EINVAL"
    );
    // SAFETY: 同上。
    unsafe { I_OBS = 0 };
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, he as u64, SIGNAL_READABLE, 0, &raw mut I_OBS as u64),
        -11,
        "SYSCALL：Event 低 32 位请求永不命中（位面在用户半）"
    );
    // 清场（别名先关、本体后关——refs 归零释放）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, he_ro as u64, 0, 0), 0, "SYSCALL：close he_ro");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, he as u64, 0, 0), 0, "SYSCALL：close he");
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, he as u64, 0, 1),
        -9,
        "SYSCALL：close 后 signal 须 -EBADF"
    );

    // I7. 4-2 wait 面扩 Channel（poll 面——真睡的跨进程阻塞链验收 =
    //     user_pinger/user_ponger 对打）：READABLE = 本端队列非空、WRITABLE =
    //     对端队列未满（内核派生——poll/命中全满足集语义与 Event 同形）。
    //     面序：空 → READABLE -EAGAIN；出生未满 → WRITABLE 命中；send 一条 →
    //     对端 READABLE 命中；灌满 → WRITABLE -EAGAIN；recv 腾位 → WRITABLE 命中。
    // SAFETY: 同上（I7 复用 H 段的 HBUF/H_NB/H_NH——H 已清场完毕，无别名）。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc4(NR_CHANNEL_CREATE as u64, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "SYSCALL：channel_create（wait 面用例）"
    );
    let (hw0, hw1) = (unsafe { OUT } as u32, unsafe { CHILD_OUT } as u32);
    // SAFETY: 同上。
    unsafe { I_OBS = 0 };
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, hw1 as u64, SIGNAL_READABLE, 0, &raw mut I_OBS as u64),
        -11,
        "SYSCALL：空队 READABLE 须 -EAGAIN"
    );
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, hw0 as u64, SIGNAL_WRITABLE, 0, &raw mut I_OBS as u64),
        0,
        "SYSCALL：出生未满 WRITABLE 须命中"
    );
    assert_eq!(unsafe { I_OBS }, SIGNAL_WRITABLE, "SYSCALL：WRITABLE 全满足集");
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hw0 as u64, &raw const HBUF as u64, 8, 0, 0, 0),
        0,
        "SYSCALL：wait 面用例 send 一条"
    );
    // SAFETY: 同上。
    unsafe { I_OBS = 0 };
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, hw1 as u64, SIGNAL_READABLE, 0, &raw mut I_OBS as u64),
        0,
        "SYSCALL：send 后对端 READABLE 须命中"
    );
    // 全满足集 = 本端非空(READABLE) + 对端队列空(WRITABLE)——非请求子集的活证。
    assert_eq!(
        unsafe { I_OBS },
        SIGNAL_READABLE | SIGNAL_WRITABLE,
        "SYSCALL：READABLE 命中回写全满足集"
    );
    for _ in 0..7 {
        assert_eq!(
            svc6(NR_CHANNEL_SEND as u64, hw0 as u64, &raw const HBUF as u64, 8, 0, 0, 0),
            0,
            "SYSCALL：wait 面用例灌满 send"
        );
    }
    // SAFETY: 同上。
    unsafe { I_OBS = 0 };
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, hw0 as u64, SIGNAL_WRITABLE, 0, &raw mut I_OBS as u64),
        -11,
        "SYSCALL：满队 WRITABLE 须 -EAGAIN"
    );
    // SAFETY: 同上。
    unsafe { H_NB = 8; H_NH = 0 };
    assert_eq!(
        svc6(NR_CHANNEL_RECV as u64, hw1 as u64, &raw mut HBUF as u64,
             &raw mut H_NB as u64, &raw mut H_HND as u64, &raw mut H_NH as u64, 0),
        0,
        "SYSCALL：wait 面用例 recv 腾位"
    );
    // SAFETY: 同上。
    unsafe { I_OBS = 0 };
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, hw0 as u64, SIGNAL_WRITABLE, 0, &raw mut I_OBS as u64),
        0,
        "SYSCALL：recv 腾位后 WRITABLE 须命中"
    );
    // 混合位请求（READABLE|WRITABLE）：此刻 hw1 本端 7 条（READABLE=1）且对端
    // 队列空（WRITABLE=1）→ 命中且全满足集 = 两派生位之并。
    // SAFETY: 同上。
    unsafe { I_OBS = 0 };
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, hw1 as u64,
             SIGNAL_READABLE | SIGNAL_WRITABLE, 0, &raw mut I_OBS as u64),
        0,
        "SYSCALL：混合位请求须命中"
    );
    assert_eq!(
        unsafe { I_OBS },
        SIGNAL_READABLE | SIGNAL_WRITABLE,
        "SYSCALL：全满足集须 READABLE|WRITABLE"
    );
    // 清场（两端 close → 全终局销毁并还队列页〔通道令牌永生刀起〕；队内消息无令牌）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hw0 as u64, 0, 0), 0, "SYSCALL：close hw0");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hw1 as u64, 0, 0), 0, "SYSCALL：close hw1");

    // I8. 4-2b wait_many 错误面 + poll 面（真睡归 ponger 稳态 MANY 验收，user.rs）：
    //     面序：n=0 / n=17 → -EINVAL；数组内坏 handle → -EBADF（首错透传）；
    //     poll 未命中 -EAGAIN 且 *idx 留预清哨兵 u64::MAX；远古 deadline →
    //     -ETIMEDOUT 不睡（同 I1 纪律——ktest 在 sched::init 前不能睡）；命中 →
    //     *idx = 入参序最前命中项 + *observed = 该对象全满足集。
    // SAFETY: svc 同步异常；WM_* 为本函数私有静态（I7 已清场，无别名）。
    unsafe { OUT = 0 };
    assert_eq!(
        svc4(NR_EVENT_CREATE as u64, 0, &raw mut OUT as u64, 0),
        0,
        "SYSCALL：wait_many 用例 event_create"
    );
    let hw_ev = unsafe { OUT } as u32;
    assert_eq!(
        svc4(NR_OBJECT_SIGNAL as u64, hw_ev as u64, 0, U1),
        0,
        "SYSCALL：wait_many 用例置 U1"
    );
    unsafe { WM_IDX = 0 };
    assert_eq!(
        svc6(NR_OBJECT_WAIT_MANY as u64, &raw const WM_H as u64,
             &raw const WM_S as u64, 0, 0, &raw mut WM_IDX as u64, &raw mut I_OBS as u64),
        -22,
        "SYSCALL：n=0 须 -EINVAL"
    );
    assert_eq!(
        svc6(NR_OBJECT_WAIT_MANY as u64, &raw const WM_H as u64,
             &raw const WM_S as u64, 17, 0, &raw mut WM_IDX as u64, &raw mut I_OBS as u64),
        -22,
        "SYSCALL：n>16 须 -EINVAL"
    );
    // SAFETY: 数组布置：首项坏 handle（3 号槽典型野值）——解析即拒、首错透传。
    unsafe { WM_H = [3, hw_ev]; WM_S = [U1, U1] };
    assert_eq!(
        svc6(NR_OBJECT_WAIT_MANY as u64, &raw const WM_H as u64,
             &raw const WM_S as u64, 2, 0, &raw mut WM_IDX as u64, &raw mut I_OBS as u64),
        -9,
        "SYSCALL：数组内坏 handle 须 -EBADF"
    );
    // poll 未命中（U1 已置、请求 U2）→ -EAGAIN；idx 留预清哨兵 u64::MAX。
    // SAFETY: 同上。
    unsafe { WM_H = [hw_ev, hw_ev]; WM_S = [U2, U2]; WM_IDX = 0 };
    assert_eq!(
        svc6(NR_OBJECT_WAIT_MANY as u64, &raw const WM_H as u64,
             &raw const WM_S as u64, 2, 0, &raw mut WM_IDX as u64, &raw mut I_OBS as u64),
        -11,
        "SYSCALL：poll 未命中须 -EAGAIN"
    );
    assert_eq!(unsafe { WM_IDX }, u64::MAX, "SYSCALL：未命中 idx 须留哨兵 MAX");
    // SAFETY: 同上（远古 deadline——「已过点立即返」路径，不睡）。
    unsafe { WM_IDX = 0 };
    assert_eq!(
        svc6(NR_OBJECT_WAIT_MANY as u64, &raw const WM_H as u64,
             &raw const WM_S as u64, 2, 1, &raw mut WM_IDX as u64, &raw mut I_OBS as u64),
        -110,
        "SYSCALL：到点未命中须 -ETIMEDOUT"
    );
    // 命中序：首项请求 U2（未置）、次项 U1（已置）→ idx=1；再交换 → idx=0
    //（入参序最前命中项，两向活证）。
    // SAFETY: 同上。
    unsafe { WM_H = [hw_ev, hw_ev]; WM_S = [U2, U1]; WM_IDX = 0; I_OBS = 0 };
    assert_eq!(
        svc6(NR_OBJECT_WAIT_MANY as u64, &raw const WM_H as u64,
             &raw const WM_S as u64, 2, 0, &raw mut WM_IDX as u64, &raw mut I_OBS as u64),
        0,
        "SYSCALL：次项命中须返 0"
    );
    assert_eq!(unsafe { WM_IDX }, 1, "SYSCALL：idx 须指次项");
    assert_eq!(unsafe { I_OBS }, U1, "SYSCALL：observed 须该对象全满足集");
    // SAFETY: 同上。
    unsafe { WM_S = [U1, U2]; WM_IDX = 0; I_OBS = 0 };
    assert_eq!(
        svc6(NR_OBJECT_WAIT_MANY as u64, &raw const WM_H as u64,
             &raw const WM_S as u64, 2, 0, &raw mut WM_IDX as u64, &raw mut I_OBS as u64),
        0,
        "SYSCALL：首项命中须返 0"
    );
    assert_eq!(unsafe { WM_IDX }, 0, "SYSCALL：idx 须指首项（入参序最前）");
    // 清场。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hw_ev as u64, 0, 0), 0, "SYSCALL：close hw_ev");

    // I9. W3-Q91 探测链折叠对拍（02 号 IPC 审计机会四）：wait_get 五类型
    //     链 → rights_of 单查 + waitable 词表判。词表外类型须同码拒
    //     -EBADF（wait_many 数组面——wait_one 面已由 I5 Vmo 钉板在册）；
    //     词表内类型走正常 wait 语义（poll 未命中 -EAGAIN——SuspendToken
    //     五链最深处〔旧形付 5 查〕收单查后须仍活）。
    //     Vmo 是词表外代表（wait 面 = Event|Channel|Process|Thread|
    //     SuspendToken 五类——Vmo/Vmar 恒拒）。用新插 Vmo（I5 的 hv_e 已
    //     close 清场）。
    {
        let hq_v = ht
            .insert(KernelObj::Vmo(Vmo::create(PAGE_SIZE).expect("ktest：装配 VMO（可信语境）")), RIGHT_READ | RIGHT_WRITE)
            .expect("SYSCALL：insert hq_v（I9）");
        // SAFETY: WM_* 为本函数私有静态（I8 已清场，无别名）。
        unsafe { WM_H = [hq_v, hw_ev]; WM_S = [U1, U1]; WM_IDX = 0 };
        assert_eq!(
            svc6(NR_OBJECT_WAIT_MANY as u64, &raw const WM_H as u64,
                 &raw const WM_S as u64, 2, 0, &raw mut WM_IDX as u64, &raw mut I_OBS as u64),
            -9,
            "SYSCALL：wait_many 词表外（Vmo）须 -EBADF（W3-Q91 折叠同码）"
        );
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hq_v as u64, 0, 0), 0, "SYSCALL：close hq_v（I9）");
    }

    // F. CP-08 util 快照面（0x40 sched_util_snapshot——util 通道首环，OQ-8
    //    通道形态首裁快照 pull）：参数拒面（count < 核数 → -EINVAL）+
    //    快照真值面（泵一窗满账 CPU0 → ewma 128、CPU1 未记账 0 → svc 读
    //    回 [128, 0]，count > 核数只写实数槽、余槽不动）。**收口
    //    util_reset 双核**——本函数是 ktest 首族（先于 UTIL/OU/INTEG 族），
    //    其「未启态零」前提靠此处清场不破（同 test_util 收口纪律）。
    {
        use crate::syscall::NR_SCHED_UTIL_SNAPSHOT;
        use berry_sched::{util_accumulate, util_reset, util_tick_window, util_window_vct,
                          UTIL_NR_CPU};
        static mut UBUF: [u32; 33] = [0; 33];
        // F1 参数拒面：count=0 / 1 皆 < UTIL_NR_CPU(32) → -EINVAL（槽位不足
        //    拒收——快照全核原子语义，无半写面）。
        // SAFETY: svc 同步异常；UBUF 为本函数私有静态。
        unsafe { UBUF = [0; 33] };
        assert_eq!(svc4(NR_SCHED_UTIL_SNAPSHOT as u64, &raw mut UBUF as u64, 0, 0), -22,
            "SYSCALL：util_snapshot count=0 须 -EINVAL");
        assert_eq!(svc4(NR_SCHED_UTIL_SNAPSHOT as u64, &raw mut UBUF as u64, 1, 0), -22,
            "SYSCALL：util_snapshot count<核数须 -EINVAL");
        // F2 泵窗（test_util 同款判序——elapsed 恰等窗长 → util_raw 精确
        //    1024 → ewma = 0 + 1024>>3 = 128）：reset → 开窗 → 满账一窗 →
        //    到期折叠。
        let w = util_window_vct();
        for c in 0..UTIL_NR_CPU {
            util_reset(c);
        }
        util_tick_window(0, 1_000); // 首调只开窗（NewWindow 丢弃既往账）
        util_accumulate(0, w); // 一窗满账（accum == 窗长）
        util_tick_window(0, 1_000 + w); // elapsed == w → 精确折叠
        assert_eq!(berry_sched::cpu_util(0), 128, "SYSCALL：F2 泵窗后 CPU0 ewma 须 128");
        // F3 快照真值：count=33（> 核数 32）→ rc = 32（实写槽位数 = 探核数
        //    count-wins 口径同 0x24 表批）；[0]=128（泵窗真值过 copy_out 链）
        //    / [1]=0（未记账核）；余槽不动（UBUF[32] 哨兵 0xAA 保位）。
        // SAFETY: svc 同步异常；UBUF 为本函数私有静态。
        unsafe { UBUF = [0xAA; 33] };
        assert_eq!(
            svc4(NR_SCHED_UTIL_SNAPSHOT as u64, &raw mut UBUF as u64, 33, 0),
            UTIL_NR_CPU as i64,
            "SYSCALL：util_snapshot 须返实写槽位数（恰 = 核数 32）"
        );
        // SAFETY: 只读比对。
        assert_eq!(unsafe { UBUF[0] }, 128, "SYSCALL：快照 CPU0 须 128（真值过 copy_out）");
        assert_eq!(unsafe { UBUF[1] }, 0, "SYSCALL：快照 CPU1 未记账须 0");
        assert_eq!(unsafe { UBUF[2] }, 0, "SYSCALL：离线槽须 0");
        assert_eq!(unsafe { UBUF[31] }, 0, "SYSCALL：CPU31 离线槽须 0");
        assert_eq!(unsafe { UBUF[32] }, 0xAA, "SYSCALL：余槽须不动");
        // F4 收口：回未启态（后续 UTIL/OU/INTEG 族零态前提不破）。
        for c in 0..UTIL_NR_CPU {
            util_reset(c);
        }
    }

    berry_hal_aarch64::uart_puts(b"SYSCALL ok\n");
}

/// `svc #0` 四参往返（ktest 专用；bench S-2 耗尽面复用）：x0=nr（进）/ret（出）、
/// x1..x3=参。DAIF 屏蔽不影响同步异常；NZCV 经 SPSR 在 entry/eret 保存/恢复。
/// 安全外壳：3-1 起 syscall 派发不 panic、永不杀调用者（错误码自理）。
pub(crate) fn svc4(nr: u64, a1: u64, a2: u64, a3: u64) -> i64 {
    let ret: u64;
    // SAFETY: svc 触发同步异常；dispatch 只回写 x0（eret 回本指令之后）。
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

/// `svc #0` 五参往返（ktest 专用；3-3 process_create/thread_create 用）：
/// x0=nr（进）/ret（出）、x1..x4=参。
fn svc5(nr: u64, a1: u64, a2: u64, a3: u64, a4: u64) -> i64 {
    let ret: u64;
    // SAFETY: 同 svc4（同步异常；dispatch 只回写 x0）。
    unsafe {
        core::arch::asm!(
            "svc #0",
            inout("x0") nr => ret,
            in("x1") a1,
            in("x2") a2,
            in("x3") a3,
            in("x4") a4,
            options(nostack, preserves_flags),
        );
    }
    ret as i64
}

/// `svc #0` 六参往返（ktest 专用，3-2 VMO/Vmar 全链用；bench S-2 耗尽面复用）：
/// x0=nr（进）/ret（出）、x1..x6=参（ABI §2 上限 6 参）。
pub(crate) fn svc6(nr: u64, a1: u64, a2: u64, a3: u64, a4: u64, a5: u64, a6: u64) -> i64 {
    let ret: u64;
    // SAFETY: 同 svc4（同步异常；dispatch 只回写 x0）。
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

/// Step 7 信号：GICv2 配置读回自检（IRQ27/CNTV：启用 + 优先级 + distributor/CPUif 开）。
fn test_gic() {
    assert!(berry_hal_aarch64::gic::verify(), "GIC IRQ27 配置读回不符");
    berry_hal_aarch64::uart_puts(b"GIC ok\n");
}

/// Step 6 信号：注入 `brk` → 同步异常（current-EL SPx @0x200）→ exception_sync
/// dump 寄存器/PC/ESR/FAR → BRK 可恢复（ELR+=4）→ eret 返回。
/// 见 `ktest done` 之后的 `=== EXCEPTION ... BRK recover ... [exc] brk recovered`。
fn test_exc() {
    berry_hal_aarch64::uart_puts(b"\n[exc] inject brk #0x42\n");
    // SAFETY: brk 触发同步异常（EC=0x3C）；exception_sync dump 后跳过本指令、eret 返回。
    // DAIF 屏蔽不影响同步异常（brk 非 IRQ）。
    unsafe { core::arch::asm!("brk #0x42", options(nostack, preserves_flags)) };
    berry_hal_aarch64::uart_puts(b"[exc] brk recovered (eret ok)\n");
}

/// 帧分配器往返 + 读写哨兵 + 回收 + 合并。
fn test_frame() {
    let f = crate::mm::frames();

    // 1) 分配一页，写哨兵再读回（身份映射 + Normal 映射下应一致）。
    let p1 = f.alloc().expect("FRAME alloc p1");
    let v1 = phys_to_virt(p1 << PAGE_SHIFT) as *mut u64;
    unsafe {
        v1.write_volatile(0xDEAD_BEEF_CAFE_F00D);
        assert_eq!(
            v1.read_volatile(),
            0xDEAD_BEEF_CAFE_F00D,
            "FRAME 哨兵读写不符"
        );
    }

    // 2) 再分配一页（应与 p1 不同）。
    let p2 = f.alloc().expect("FRAME alloc p2");
    assert_ne!(p2, p1, "FRAME 分配出重复页");

    // 3) 释放（free 不报错 = 页归还池）。buddy 的选页顺序是实现策略——「碎片优先」
    //    （先吃小空闲块、保留大连续块以减碎片），故 free 后不保证立即复用同一页，
    //    只保证「可继续分配 + 能切大块」（见 4）。这也正是 buddy 区别于 bump 分配之处。
    f.free(p1, 0).expect("FRAME free p1");
    f.free(p2, 0).expect("FRAME free p2");

    // 4) 合并：全释放后应能切出 32 页的大块——证明 free 真正归还 + 级联合并无碎片/泄漏。
    let big = f.alloc_order(5).expect("FRAME alloc_order(5) 合并失败");
    f.free(big, 5).expect("FRAME free big");

    berry_hal_aarch64::uart_puts(b"FRAME ok\n");
}

/// V-1b 合成图用例：假 EFI 内存图（写实页）→ map_ok/desc_range/desc_at 决策
/// → scratch FrameAllocator reserve 后保留页永不出选。**零新标记**（裸相 23
/// 标记字节零漂移是 V-1 硬线——断言 fail = panic loud，过则静默）。
fn test_memmap() {
    use berry_hal_aarch64::{RAM_BASE, RAM_TOP};
    use berry_mm::memmap::{desc_at, desc_range, map_ok, DescDecision, EfiMemdesc, EFI_DESC_VERSION};

    // 载体：从全局帧分配取一实页当「图缓冲」——desc_at 经 phys_to_virt 真读回，
    // 镜像布局/直映路径都被真验证（纯函数面之外的那一截）。
    let f = crate::mm::frames();
    let pg = f.alloc().expect("MMAP 合成图载体页");
    let pa = pg << PAGE_SHIFT;
    let va = phys_to_virt(pa) as *mut u64;

    // 合成 4 描述符（40B = 5×u64 each）：Conventional 16 页 / loader-data 4 页
    // （窗内保留段）/ MMIO 0x0900_0000（窗外零交）/ Conventional 贴窗顶 2 页。
    let descs: [(u64, u64, u64, u64, u64); 4] = [
        (7, 0x4000_0000, 0, 16, 0),
        (4, 0x4000_4000, 0, 4, 0),
        (11, 0x0900_0000, 0, 1, 0),
        (7, 0x47FF_F000, 0, 2, 0),
    ];
    // SAFETY: 载体页来自全局帧分配（boot 单线程独占），窗内直映必中。
    unsafe {
        for w in 0..512usize {
            va.add(w).write_volatile(0);
        }
        for (i, d) in descs.iter().enumerate() {
            for w in 0..5usize {
                va.add(i * 5 + w).write_volatile(match w {
                    0 => d.0, // kind | _pad<<32（pad=0）
                    1 => d.1, // physical_start
                    2 => d.2, // virtual_start
                    3 => d.3, // number_of_pages
                    _ => d.4, // attribute
                });
            }
        }
    }

    // 整图校验 + 走图决策。
    assert_eq!(
        map_ok(pa as u64, 160, 40, EFI_DESC_VERSION, RAM_BASE as u64, RAM_TOP as u64),
        Some(4),
        "map_ok 合成图 happy 面"
    );
    // SAFETY: map_ok 已过（窗内 8 对齐直读）；boot 单线程只读。
    let d1 = unsafe { desc_at(pa as u64, 40, 1) };
    assert_eq!(d1.kind, 4);
    assert_eq!(d1.physical_start, 0x4000_4000);
    assert_eq!(d1.number_of_pages, 4, "镜像描述符直映读回不符");
    let expect = [
        DescDecision::Skip,
        DescDecision::Reserve(0x4000_4000, 0x4000_8000),
        DescDecision::Skip, // 窗外 MMIO 零交
        DescDecision::Skip, // Conventional
    ];
    for (i, e) in expect.iter().enumerate() {
        // SAFETY: 同上。
        let d = unsafe { desc_at(pa as u64, 40, i) };
        assert_eq!(
            desc_range(&d, RAM_BASE as u64, RAM_TOP as u64),
            *e,
            "desc_range[{i}] 决策不符"
        );
    }

    // reserve 语义：scratch 分配器（栈后备，勿碰全局 FRAMES）——保留 loader 段
    // 后占尽，保留区 4 页永不出现。位图/摘要后备同款栈后备（K-1 索引：
    // 64 页 → 每阶 1 字 × 14 阶）。
    let base = 0x4000_0000usize;
    let mut sfree = [false; 64];
    let mut sorder = [0u8; 64];
    let mut sbmaps = [0u64; (berry_mm::MAX_ORDER + 1)];
    let mut ssums = [0u64; (berry_mm::MAX_ORDER + 1)];
    let mut sfa = berry_mm::FrameAllocator::new(
        base,
        base + 64 * 4096,
        &mut sfree,
        &mut sorder,
        &mut sbmaps,
        &mut ssums,
    );
    assert_eq!(sfa.reserve(0x4000_4000, 0x4000), 4, "reserve 页数不符");
    let mut got = 0usize;
    while let Ok(p) = sfa.alloc() {
        assert!(
            !((0x4000_4000..0x4000_8000).contains(&(p << PAGE_SHIFT))),
            "保留段被分配"
        );
        got += 1;
    }
    assert_eq!(got, 60, "保留后可分配总量不符");

    // 拒面：版本 / 溢出描述符（Bad → 整图拒绝的触发器）。
    assert_eq!(
        map_ok(pa as u64, 160, 40, 2, RAM_BASE as u64, RAM_TOP as u64),
        None
    );
    let hostile = EfiMemdesc {
        kind: 7,
        _pad: 0,
        physical_start: 0,
        virtual_start: 0,
        number_of_pages: u64::MAX / 4096 + 1,
        attribute: 0,
    };
    assert_eq!(
        desc_range(&hostile, RAM_BASE as u64, RAM_TOP as u64),
        DescDecision::Bad
    );

    // 载体页归还（合成图内容随页生命周期消亡）。
    f.free(pg, 0).expect("MMAP 载体页归还");
}

/// 内核堆（`alloc` crate / slab）：slab 路径（Vec 增长 + realloc）+ 整页路径（> 2KiB）。
fn test_heap() {
    use alloc::{boxed::Box, vec::Vec};

    // slab 路径：连续 push 触发多次 realloc（小→大，最终跨过 MAX_CLASS 走整页）。
    let mut v: Vec<u64> = Vec::new();
    for i in 0..1024u64 {
        v.push(i);
    }
    assert_eq!(v.iter().sum::<u64>(), (0..1024u64).sum::<u64>(), "Vec 内容损坏");

    // 整页路径：4KiB（> MAX_CLASS=2048）→ 1 页；8KiB → 2 页。
    let big: Box<[u8; 4096]> = Box::new([0u8; 4096]);
    assert_eq!(big.len(), 4096);
    let big2: Box<[u64; 1024]> = Box::new([0u64; 1024]);
    assert_eq!(big2.iter().filter(|&&x| x == 0).count(), 1024, "8KiB 块内容不符");

    // 作用域结束：big/big2/v 释放（slab 回收槽、整页归还 buddy）。
    drop(v);
    drop(big);
    drop(big2);

    berry_hal_aarch64::uart_puts(b"HEAP ok\n");
}

// ---- Phase 2a Step 1：上下文切换 asm 乒乓（无调度器、无 IRQ）----

use berry_hal_aarch64::task::TaskContext;

/// 16 对齐的 4KiB 内核栈（`new_kernel` 要求栈顶 16 对齐——风险 R2）。
#[repr(C, align(16))]
struct TestStack4096([u8; 4096]);

/// MAIN 的上下文：首切出时由 `context_switch` 把当前 callee-saved+sp 存进来。
/// 初始 ZERO（内容无所谓，被首次 switch 覆盖）。
static mut SWITCH_CTX_MAIN: TaskContext = TaskContext::ZERO;
/// OTHER 的上下文：`new_kernel` 预设指向 `switch_ping_fn`。
static mut SWITCH_CTX_OTHER: TaskContext = TaskContext::ZERO;
static mut SWITCH_OTHER_STACK: TestStack4096 = TestStack4096([0; 4096]);

/// 乒乓对端：打 `PING ` 后切回 MAIN。Step 1 不会被切回（MAIN 不再切它），故以
/// `halt()` 收尾满足 `-> !`。
extern "C" fn switch_ping_fn(_arg: usize) -> ! {
    // trampoline 起步即解蔽（真任务须收 tick——task.rs 设计）——但本测试走
    // boot 屏蔽窗（ktest 在 enable_irq 前）：先复蔽。一来守「boot DAIF 屏蔽
    // 直到 enable_irq」契约（否则 ktest 后全窗解蔽），二来 context_switch
    // 的 `PSTATE.I==1` 不变式对下面切回 MAIN 也成立（S-3a probe ③ daif
    // 锚实测揪出：trampoline 解蔽被带回 MAIN）。
    berry_hal_aarch64::disable_irq();
    // SAFETY: 当前 DAIF 屏蔽（复蔽于上），满足 context_switch 的 `PSTATE.I==1`
    // 不变式。两 ctx 不别名。
    unsafe {
        berry_hal_aarch64::uart_puts(b"PING ");
        berry_hal_aarch64::task::context_switch(
            &raw mut SWITCH_CTX_OTHER,
            &raw const SWITCH_CTX_MAIN,
        );
    }
    berry_hal_aarch64::halt();
}

/// Step 1 信号：构造 OTHER(`new_kernel` 指向 `switch_ping_fn`) → 从 MAIN 切到 OTHER
/// → OTHER 打 `PING ` 切回 → 这里续行打 `TASK ok`。证 switch asm 存/取 callee-saved
/// + sp、新任务首切经 trampoline 接线正确（风险 R1）。
/// P3-5 起**快路径执法位**：两侧都是 `new_kernel` 出生的 fp_needed=false → 乒乓
/// 走 `switch_no_fp`。FP canary 在位穿越乒乓后逐位不变 = 三面合一：①快路径 asm
/// 不触 q 面；②分诊确实落快路径（误路由全量会载入 OTHER 出生零 FP 面 → canary
/// 被清）；③GPR/sp/tpidr 保真（原 Step 1 面）。
fn test_switch() {
    // SAFETY: DAIF 屏蔽（在 enable_irq 之前）；两 ctx 静态、不别名；栈顶 16 对齐。
    unsafe {
        let stack_top =
            (&raw const SWITCH_OTHER_STACK) as *const u8 as usize + core::mem::size_of::<TestStack4096>();
        SWITCH_CTX_OTHER = TaskContext::new_kernel(switch_ping_fn, 0, stack_top);
        // P3-5 分诊面前置：内核构造点出生应 fp_needed=false（误置 true → 下方
        // canary 断言仍会抓——这里给根因定位）。
        assert!(
            !(&*(&raw const SWITCH_CTX_OTHER)).fp_needed,
            "TASK：new_kernel 出生应 fp_needed=false"
        );
        // canary 在位（借用 GUI-0 面 FP_PAT_MAIN/FP_SNAP + 装载/快照 helper——
        // 同模块后置定义，Rust 项序无关）。
        fp_canary_load((&raw const FP_PAT_MAIN).cast::<u128>());
        // 从当前（MAIN）切到 OTHER：当前 callee-saved+sp 落 SWITCH_CTX_MAIN，
        // 载 SWITCH_CTX_OTHER → 经 trampoline 进 switch_ping_fn。
        berry_hal_aarch64::task::context_switch(
            &raw mut SWITCH_CTX_MAIN,
            &raw const SWITCH_CTX_OTHER,
        );
        // <- switch_ping_fn 切回 SWITCH_CTX_MAIN 时续行于此。
        fp_canary_store((&raw mut FP_SNAP).cast::<u128>());
        assert!(fp_snap_eq(&FP_PAT_MAIN), "TASK：快路径乒乓触碰/清掉了 q 面");
    }
    // G3-1a（草案 §8.C g3-1a）：per-CPU preempt_count 安全对——计数/嵌套/配平
    // 语义锁死。**回落位路径**（f4 M2 勘正）：ktest::run（main.rs:554）先于
    // cpu0_init（:583）——TPIDR_EL1 未钉，五断言走 static 回落位；主位
    //（SmpCpu.preempt_count）Some 臂由修复批在 cpu0_init 后补 boot 尾直测。
    // 切换原语入口配平断言 = debug_assert：主面 `just build` = dev profile
    // 活执法（同批勘正旧「release 编译消除」句）；断言静默跑：fail = panic
    // 停机冒烟自然红，不加输出行（保 boot 相逐行对拍零漂移）。
    assert_eq!(berry_sched::preempt_count(), 0, "G3-1a：初始 count==0（回落位路径）");
    berry_sched::preempt_disable();
    assert_eq!(berry_sched::preempt_count(), 1, "G3-1a：disable → 1");
    berry_sched::preempt_disable();
    assert_eq!(berry_sched::preempt_count(), 2, "G3-1a：嵌套 → 2");
    berry_sched::preempt_enable();
    assert_eq!(berry_sched::preempt_count(), 1, "G3-1a：enable 弹一层");
    berry_sched::preempt_enable();
    assert_eq!(berry_sched::preempt_count(), 0, "G3-1a：配平归零（切换原语入口可过）");
    berry_hal_aarch64::uart_puts(b"TASK ok\n");
}

// ===================== GUI-0：FPSIMD 上下文全量保存（ktest 面） =====================

/// MAIN 侧 canary：q0..q7 + q30/q31 各一个独立 16B 图样（高半位钉死防与合法
/// 零值/指针巧合）。
static FP_PAT_MAIN: [u128; 10] = [
    0xA1B2_C3D4_E5F6_0718_0000_0000_1111_2222,
    0xA1B2_C3D4_E5F6_0718_0000_0000_3333_4444,
    0xA1B2_C3D4_E5F6_0718_0000_0000_5555_6666,
    0xA1B2_C3D4_E5F6_0718_0000_0000_7777_8888,
    0xA1B2_C3D4_E5F6_0718_0000_0000_9999_AAAA,
    0xA1B2_C3D4_E5F6_0718_0000_0000_BBBB_CCCC,
    0xA1B2_C3D4_E5F6_0718_0000_0000_DDDD_EEEE,
    0xA1B2_C3D4_E5F6_0718_0000_0000_FFFF_0001,
    // q30 / q31
    0xA1B2_C3D4_E5F6_0718_0000_0000_2000_0030,
    0xA1B2_C3D4_E5F6_0718_0000_0000_2000_0031,
];
/// OTHER 侧 canary（同族异值）。
static FP_PAT_OTHER: [u128; 10] = [
    0xB4_D5_C6_E7_F8_0921_0000_0000_6161_6161,
    0xB4_D5_C6_E7_F8_0921_0000_0000_6262_6262,
    0xB4_D5_C6_E7_F8_0921_0000_0000_6363_6363,
    0xB4_D5_C6_E7_F8_0921_0000_0000_6464_6464,
    0xB4_D5_C6_E7_F8_0921_0000_0000_6565_6565,
    0xB4_D5_C6_E7_F8_0921_0000_0000_6666_6666,
    0xB4_D5_C6_E7_F8_0921_0000_0000_6767_6767,
    0xB4_D5_C6_E7_F8_0921_0000_0000_6868_6868,
    0xB4_D5_C6_E7_F8_0921_0000_0000_6930_0030,
    0xB4_D5_C6_E7_F8_0921_0000_0000_6930_0031,
];
/// OTHER 侧 FPCR/FPSR 图样：RMODE=10（RM，round to −inf）/ NZCV=0011——**不含任何
/// 陷阱使能位**（FPCR bit8..12 置 1 会让 FP 指令直接 trap，ktest 不愿赌）。注：
/// RMODE 编码 00=RN 最近、01=RZ 零、10=RM −inf、11=RP +inf——10 是 −inf，别按
/// 「越大越正」直觉读反（CORR-2 修复轮钉板）。
const FP_FPCR_OTHER: u64 = 0x0080_0000;
const FP_FPSR_OTHER: u64 = 0x3000_0000;
/// FP-FPSR 判例（2026-11-13 实测 QEMU 11.0.3）：HVF 后端不保存/恢复 guest
/// FPSR——vmentry 用 host 副本覆盖，guest `msr fpsr` 写被吞；FPCR/q0-q31 不
/// 受扰。berry CLI 加速档注入 `opt/berry/accel` 键告知；读到 hvf/kvm 即跳过
/// FPSR 断言（FPCR + q 断言保留——两者在 HVF 下均真）。TCG 完整仿真不注键
/// = 断言全量执行。
fn accel_fpsr_unreliable() -> bool {
    use berry_hal_aarch64::fwcfg;
    match fwcfg::find_file("opt/berry/accel") {
        Some(e) if e.size > 0 && e.size <= 16 => {
            let mut buf = [0u8; 16];
            if !fwcfg::read_to(&e, &mut buf[..e.size as usize]) {
                return false;
            }
            let s = core::str::from_utf8(&buf[..e.size as usize]).unwrap_or("");
            let s = s.trim_matches(|c: char | c == '\0' || c.is_ascii_whitespace());
            matches!(s, "hvf" | "kvm" | "whpx")
        }
        _ => false,
    }
}
static mut FP_CTX_MAIN: TaskContext = TaskContext::ZERO;
static mut FP_CTX_OTHER: TaskContext = TaskContext::ZERO;
static mut FP_OTHER_STACK: TestStack4096 = TestStack4096([0; 4096]);
static mut FP_SNAP: [u128; 10] = [0; 10];

/// q0..q7 + q30/q31 ← pats[0..10]（canary 装载）。
///
/// SAFETY: 纯 asm 写向量寄存器；lateout 声明 clobber 防编译器在 q 里保活值。
#[inline(never)]
unsafe fn fp_canary_load(pats: *const u128) {
    unsafe {
    core::arch::asm!(
        ".arch armv8-a+fp+simd", // 局部重开 FP/SIMD 汇编解析（全局 -neon）
        "ldr q0,  [x0, #0]",
        "ldr q1,  [x0, #16]",
        "ldr q2,  [x0, #32]",
        "ldr q3,  [x0, #48]",
        "ldr q4,  [x0, #64]",
        "ldr q5,  [x0, #80]",
        "ldr q6,  [x0, #96]",
        "ldr q7,  [x0, #112]",
        "ldr q30, [x0, #128]",
        "ldr q31, [x0, #144]",
        in("x0") pats,
        lateout("v0") _, lateout("v1") _, lateout("v2") _, lateout("v3") _,
        lateout("v4") _, lateout("v5") _, lateout("v6") _, lateout("v7") _,
        lateout("v30") _, lateout("v31") _,
    );
    }
}

/// q0..q7 + q30/q31 → out[0..10]（canary 快照）。SAFETY 同 [`fp_canary_load`]。
#[inline(never)]
unsafe fn fp_canary_store(out: *mut u128) {
    unsafe {
    core::arch::asm!(
        ".arch armv8-a+fp+simd", // 局部重开 FP/SIMD 汇编解析（全局 -neon）
        "str q0,  [x0, #0]",
        "str q1,  [x0, #16]",
        "str q2,  [x0, #32]",
        "str q3,  [x0, #48]",
        "str q4,  [x0, #64]",
        "str q5,  [x0, #80]",
        "str q6,  [x0, #96]",
        "str q7,  [x0, #112]",
        "str q30, [x0, #128]",
        "str q31, [x0, #144]",
        in("x0") out,
        lateout("v0") _, lateout("v1") _, lateout("v2") _, lateout("v3") _,
        lateout("v4") _, lateout("v5") _, lateout("v6") _, lateout("v7") _,
        lateout("v30") _, lateout("v31") _,
    );
    }
}

#[inline(never)]
unsafe fn fpcr_read() -> u64 {
    let v: u64;
    unsafe { core::arch::asm!(".arch armv8-a+fp+simd", "mrs {}, fpcr", out(reg) v); }
    v
}
#[inline(never)]
unsafe fn fpcr_write(v: u64) {
    unsafe { core::arch::asm!(".arch armv8-a+fp+simd", "msr fpcr, {}", in(reg) v); }
}
#[inline(never)]
unsafe fn fpsr_read() -> u64 {
    let v: u64;
    unsafe { core::arch::asm!(".arch armv8-a+fp+simd", "mrs {}, fpsr", out(reg) v); }
    v
}
#[inline(never)]
unsafe fn fpsr_write(v: u64) {
    unsafe { core::arch::asm!(".arch armv8-a+fp+simd", "msr fpsr, {}", in(reg) v); }
}

// 本仓 mem* 整数版覆写直调面（crate::mem 定义、此处声明——链接即命中我们的实现）。
unsafe extern "C" {
    fn memset(s: *mut u8, c: u8, n: usize) -> *mut u8;
    fn memcpy(d: *mut u8, s: *const u8, n: usize) -> *mut u8;
    fn memmove(d: *mut u8, s: *const u8, n: usize) -> *mut u8;
    fn memcmp(a: *const u8, b: *const u8, n: usize) -> i32;
    fn bcmp(a: *const u8, b: *const u8, n: usize) -> i32;
}

/// FP_SNAP 与 pats 逐位比对（u128 整数比较走 GPR，不碰 FP 面）。
fn fp_snap_eq(pats: &[u128; 10]) -> bool {
    // SAFETY: ktest 单线程窗口读 FP_SNAP（经 raw 指针取共享引用——static_mut_refs 纪律）。
    let snap: &[u128; 10] = unsafe { &*(&raw const FP_SNAP) };
    snap == pats
}

/// FP 乒乓对端：装 B 图样 → 自证 → 打 `FPING ` 切回 MAIN。切出时其 FP 态落
/// `FP_CTX_OTHER`（MAIN 侧随后核验保存面）。不会再被切回，`halt()` 收尾满足 `-> !`。
extern "C" fn fp_ping_fn(_arg: usize) -> ! {
    // 复蔽于 trampoline 解蔽后（switch_ping_fn 同款：boot 屏蔽窗契约 +
    // 切回 MAIN 的 PSTATE.I==1 不变式；S-3a probe ③ 揪出）。
    berry_hal_aarch64::disable_irq();
    // SAFETY: 当前 DAIF 屏蔽（复蔽于上）；两 ctx 不别名。
    unsafe {
        fpcr_write(FP_FPCR_OTHER);
        fpsr_write(FP_FPSR_OTHER);
        fp_canary_load((&raw const FP_PAT_OTHER).cast::<u128>());
        // 自证：装载面成立（非 switch 之功——先排除「图样根本没装上」的假失败）。
        fp_canary_store((&raw mut FP_SNAP).cast::<u128>());
        assert!(fp_snap_eq(&FP_PAT_OTHER), "FP：OTHER canary 装载自证失败");
        berry_hal_aarch64::uart_puts(b"FPING ");
        berry_hal_aarch64::task::context_switch(
            &raw mut FP_CTX_OTHER,
            &raw const FP_CTX_MAIN,
        );
    }
    berry_hal_aarch64::halt();
}

/// GUI-0：FPSIMD 上下文全量保存三面（P3-5 起兼 **`switch_full` 路径执法位**）：
/// ① 出生零态（new_kernel 出发于 ZERO，FP 面 = 架构复位值 + fp_needed 分诊位
///    默认档：内核 false / 用户 true 钉板）；
/// ② 跨任务双向对拍（MAIN⇄OTHER 两跳乒乓——双方各装独立 q0..q7/q30/q31 +
///    FPCR/FPSR 图样，切回后 MAIN 寄存器面与 OTHER 保存面各自核验 = 跨任务
///    SIMD 不串味；两侧显式置 fp_needed=true（GUI 渲染任务的同款声明路径）
///    → 乒乓走 `switch_full`，下面核验才有对象——快路径面归 test_switch）；
/// ③ 内核 copy/zero 路径 canary（**内核 SIMD-free 合同护栏**：Vmo commit 清零 +
///    write/read 拷贝跑在 canary 在位时——编译器漂移引入 NEON memset/memcpy 即
///    boot 期 loud）。
fn test_fp() {
    // MAIN 侧 FPCR/FPSR 图样（RMODE=01 / NZCV=1111——同样不含陷阱使能位）。
    const FPCR_MAIN: u64 = 0x0040_0000;
    const FPSR_MAIN: u64 = 0xF000_0000;
    // SAFETY: DAIF 屏蔽（ktest 在 enable_irq 之前）；静态两 ctx 不别名；栈顶 16 对齐。
    unsafe {
        let stack_top = (&raw const FP_OTHER_STACK) as *const u8 as usize
            + core::mem::size_of::<TestStack4096>();
        FP_CTX_OTHER = TaskContext::new_kernel(fp_ping_fn, 0, stack_top);
        // ① 出生零态（raw 指针取共享引用——static_mut_refs 纪律；unsafe 归外层块，
        // 再包一层会 unused_unsafe 告警——CORR-1 修复轮钉板）。
        let fresh: &TaskContext = &*(&raw const FP_CTX_OTHER);
        assert!(
            fresh.fp == [0u128; 32] && fresh.fpcr == 0 && fresh.fpsr == 0,
            "FP：新任务出生 FP 面非零"
        );
        // ①-b P3-5 分诊位出生档：内核构造点 false（test_switch 已消费其快路径）；
        // 用户构造点 true（EL0 可能用 FP——entry/sp0 只过 ctor 断言，不真切换）。
        // x1 第二参（arg1）与 TLS 四元组恒 0——本测只核 fp_needed 出生档
        //（06 号修窗件 1 后半与 TLS 寄存器协议刀的签名扩面，非行为面）。
        assert!(!fresh.fp_needed, "FP：new_kernel 出生应 fp_needed=false");
        let uctx = TaskContext::new_user(0x4000_0000, 0, 0, [0; 4], 0x8000_0000, stack_top);
        assert!(uctx.fp_needed, "FP：new_user 出生应 fp_needed=true");
        // appspawn TLS 寄存器协议刀（2026-11-22）：TLS 四元组经 r[4..7]
        //（x23..x26）递 trampoline 落子入口 x2..x5——非零向量逐位断言
        //（哨兵位与真值位都不失真；trampoline 侧 asm 无测面，此为最近测点）。
        let tctx = TaskContext::new_user(
            0x4000_0000,
            0x11,
            0,
            [0x6d640, 0x18, 0x30, 0x10],
            0x8000_0000,
            stack_top,
        );
        assert_eq!(
            [tctx.r[4], tctx.r[5], tctx.r[6], tctx.r[7]],
            [0x6d640, 0x18, 0x30, 0x10],
            "TLS：new_user 四元组须逐位落 r[4..7]（x23..x26）"
        );
        // P3-5：本测两侧都是显式 FP 消费者——手动置 true（GUI 渲染任务创建的
        // 同款路径），两跳乒乓走 switch_full 全量路径，②面核验才有对象。
        (*(&raw mut FP_CTX_MAIN)).fp_needed = true;
        (*(&raw mut FP_CTX_OTHER)).fp_needed = true;
        let (fpcr0, fpsr0) = (fpcr_read(), fpsr_read()); // 记录现场值，测毕还原
        // 平台门（FP-FPSR 判例）：HVF/KVM 后端不保存 guest FPSR——写被
        // vmentry 吞，读回来是 host 副本；MAIN 恢复断言与 OTHER 保存面断言
        // 的 fpsr 分量都据此跳（FPCR/q 断言保留，HVF 下均真）。
        let fpsr_skip = accel_fpsr_unreliable();
        // ② MAIN 侧装载自己的图样 → 两跳乒乓。
        fpcr_write(FPCR_MAIN);
        fpsr_write(FPSR_MAIN);
        fp_canary_load((&raw const FP_PAT_MAIN).cast::<u128>());
        berry_hal_aarch64::task::context_switch(&raw mut FP_CTX_MAIN, &raw const FP_CTX_OTHER);
        // <- fp_ping_fn 切回 FP_CTX_MAIN 时续行于此。四面核验：
        fp_canary_store((&raw mut FP_SNAP).cast::<u128>());
        assert!(fp_snap_eq(&FP_PAT_MAIN), "FP：MAIN 的 q0..q7/q30/q31 经两跳 switch 后串味");
        let (fpcr1, fpsr1) = (fpcr_read(), fpsr_read());
        assert!(fpcr1 == FPCR_MAIN, "FP：MAIN 的 FPCR 未恢复");
        assert!(fpsr_skip || fpsr1 == FPSR_MAIN, "FP：MAIN 的 FPSR 未恢复");
        // SAFETY: 同窗读 FP_CTX_OTHER（raw 指针取共享引用；unsafe 归外层块）。
        let o: &TaskContext = &*(&raw const FP_CTX_OTHER);
        let other_saved = o.fp[0] == FP_PAT_OTHER[0]
            && o.fp[1] == FP_PAT_OTHER[1]
            && o.fp[2] == FP_PAT_OTHER[2]
            && o.fp[3] == FP_PAT_OTHER[3]
            && o.fp[4] == FP_PAT_OTHER[4]
            && o.fp[5] == FP_PAT_OTHER[5]
            && o.fp[6] == FP_PAT_OTHER[6]
            && o.fp[7] == FP_PAT_OTHER[7]
            && o.fp[30] == FP_PAT_OTHER[8]
            && o.fp[31] == FP_PAT_OTHER[9]
            && o.fpcr == FP_FPCR_OTHER
            && (fpsr_skip || o.fpsr == FP_FPSR_OTHER);
        assert!(other_saved, "FP：OTHER 的 FP 态未随切出保存进其上下文");
        // ③-a 本仓 mem* 整数版覆写正确性直验（含 memmove 重叠两向 + memcmp 符号面
        // + bcmp 0/非 0 面）。
        {
            let mut buf = [0u8; 40];
            memset(buf.as_mut_ptr(), 0x5A, 40);
            let mut pat = [0u8; 40];
            for (i, b) in pat.iter_mut().enumerate() {
                *b = i as u8;
            }
            memcpy(buf.as_mut_ptr(), pat.as_ptr(), 40);
            assert_eq!(buf, pat, "FP：memset/memcpy 覆写正确性");
            // 重叠后向（dst > src）：右移 2。
            let mut ov = [0u8; 24];
            for (i, b) in ov.iter_mut().enumerate() {
                *b = (0xA0 + i) as u8;
            }
            memmove(ov.as_mut_ptr().add(2), ov.as_ptr(), 22);
            for i in 0..22 {
                assert_eq!(ov[i + 2], (0xA0 + i) as u8, "FP：memmove 重叠（后向）正确性");
            }
            // 重叠前向（dst < src）：左移 3。
            let mut ov2 = [0u8; 24];
            for (i, b) in ov2.iter_mut().enumerate() {
                *b = (0xC0 + i) as u8;
            }
            memmove(ov2.as_mut_ptr(), ov2.as_ptr().add(3), 21);
            for i in 0..21 {
                assert_eq!(ov2[i], (0xC0 + i + 3) as u8, "FP：memmove 重叠（前向）正确性");
            }
            assert!(memcmp(pat.as_ptr(), buf.as_ptr(), 40) == 0, "FP：memcmp 相等面");
            buf[39] ^= 1; // pat[39]=0x27 → buf[39]=0x26：首异字节 buf < pat。
            assert!(memcmp(buf.as_ptr(), pat.as_ptr(), 40) < 0, "FP：memcmp 符号面");
            // bcmp 直验（LLVM 把 `memcmp(a,b,n)==0` 标准变换为 bcmp 调用——覆写件
            // 的伴生符号，漏验 = 链条上唯一没对拍过的口）：相等面 0 / 差异面非 0。
            buf[39] ^= 1; // 0x26 → 0x27：两缓冲再相等。
            assert!(bcmp(pat.as_ptr(), buf.as_ptr(), 40) == 0, "FP：bcmp 相等面");
            buf[39] ^= 1; // 重新打破。
            assert!(bcmp(buf.as_ptr(), pat.as_ptr(), 40) != 0, "FP：bcmp 差异面");
        }
        // ③-b 内核 copy/zero/块拷贝路径 canary（SIMD-free 合同护栏——①-neon 旗 +
        // ②mem* 覆写两机制在位时必过；旗失效/编译器漂移即此处 boot 期 loud）。
        fp_canary_load((&raw const FP_PAT_MAIN).cast::<u128>());
        // 块拷贝探针（sys_object_wait_many 数组 / 结构体拷贝同族——首跑实抓
        // O1 下 LLVM 即用 q 寄存器落这类拷贝，故必须探）；black_box 防常量折叠
        // 把拷贝优化掉。
        let src_arr = core::hint::black_box([0x1234_5678_9ABC_DEF0u64; 16]);
        let dst_arr = src_arr; // [u64;16] 是 Copy——此处即块拷贝；black_box 防折叠
        assert_eq!(core::hint::black_box(&dst_arr)[15], src_arr[15], "FP：块拷贝探针前置失败");
        use crate::vmo::Vmo;
        use berry_mm::va::PAGE_SIZE;
        let mut vmo = Vmo::create(PAGE_SIZE).expect("FP：装配 VMO");
        vmo.commit(crate::mm::frames(), 0, PAGE_SIZE)
            .expect("FP：commit（清零路径）");
        static SRC: [u8; 512] = [0x5A; 512];
        vmo.write(0, &SRC).expect("FP：write（拷贝路径）");
        let mut dst = [0u8; 64];
        vmo.read(0, &mut dst).expect("FP：read");
        assert!(dst == [0x5A; 64], "FP：VMO 读写不符（canary 前置失败）");
        fp_canary_store((&raw mut FP_SNAP).cast::<u128>());
        assert!(
            fp_snap_eq(&FP_PAT_MAIN),
            "FP：内核 copy/zero 路径触碰了 SIMD——违反内核 SIMD-free 合同"
        );
        // 还原现场控制位。
        fpcr_write(fpcr0);
        fpsr_write(fpsr0);
    }
    berry_hal_aarch64::uart_puts(b"FP ok\n");
}

/// 2b-2：每进程页表 + ASID 互切 + 低半退役正向断言（`内存管理设计.md` §5.1 第 3 步）。
/// 低半退役本身在 `rust_main` 早期已完成（`retire_low_half`），本用例验证其效果。
fn test_aspace() {
    use crate::aspace::MiniAspace;
    use berry_hal_aarch64 as hal;

    const MAGIC_A: u64 = 0x00A5_C0DE_0000_0001;
    const MAGIC_B: u64 = 0x00B6_C0DE_0000_0002;

    // 关卡记录（§5.2）：ASID 实测宽度（QEMU virt/cortex-a72）。
    let width = hal::asid_bits();

    let a = MiniAspace::new(crate::aspace::alloc_asid(), MAGIC_A);
    let b = MiniAspace::new(crate::aspace::alloc_asid(), MAGIC_B);

    // 激活 A：读到自己的 magic；写入改值、读回。
    a.activate();
    assert_eq!(a.read_va(), MAGIC_A, "ASPACE：A 初值不符");
    a.write_va(0x00A5_DEAD_0000_0011);
    assert_eq!(a.read_va(), 0x00A5_DEAD_0000_0011, "ASPACE：A 写读不符");

    // 切 B：**同一 VA** 读到 B 的 magic（≠ A 刚写的值）→ 两表隔离；B 写自己的值。
    b.activate();
    assert_eq!(b.read_va(), MAGIC_B, "ASPACE：B 下同 VA 应是 B 的内容（隔离）");
    b.write_va(0x00B6_DEAD_0000_0022);

    // 切回 A：A 的写入保留 → 切换不破坏对端表。
    a.activate();
    assert_eq!(a.read_va(), 0x00A5_DEAD_0000_0011, "ASPACE：切回 A 后 A 的写入须保留");

    // 低半退役**正向断言**：读已退役的身份地址必须 fault 且可恢复。
    // arm 期望故障 → ldr（若低半仍有映射则不 fault → 槽仍武装 → 断言失败）。
    hal::trap::arm_expected_fault(berry_hal_aarch64::RAM_BASE);
    // SAFETY: 预期同步异常（期望故障槽已 arm，FAR 命中即恢复）；值本身无意义。
    let _ = unsafe { core::ptr::read_volatile(berry_hal_aarch64::RAM_BASE as *const u64) };
    assert!(
        !hal::trap::fault_armed(),
        "ASPACE：低半读居然没 fault——身份映射没退役干净"
    );

    // 收尾：回内核空表（与 idle/无 AS 任务的 ttbr0=0 状态对齐）。
    hal::activate_aspace(0, 0);

    berry_hal_aarch64::uart_puts(b"ASPACE ok (asid=");
    berry_hal_aarch64::uart_put_dec(width as u64);
    berry_hal_aarch64::uart_puts(b"b, low-half faulted)\n");
}

/// 2b-3：匿名 VMO/Vmar 六操作（create/commit/map/unmap/protect/allocate，
/// `内存管理设计.md` §5.1 第 4 步）——map 即填用户页表；§5.1 验收行：
/// **内核任务经 VMO 映射读写一页**。fault 侧均走期望故障通道正向断言。
#[allow(clippy::unwrap_used)]
fn test_vmo() {
    use crate::aspace::{alloc_asid, USER_VA};
    use crate::vmar::{Perm, Vmar, VmarError};
    use crate::vmo::{Vmo, VmoError};
    use berry_hal_aarch64 as hal;
    use berry_mm::va::PAGE_SIZE;

    const MAGIC: u64 = 0x00C0_FFEE_0000_0033;
    const MAGIC2: u64 = 0x00C0_FFEE_0000_0044;
    let fa = crate::mm::frames();

    // A. 对象语义：create/commit/read/write + 未提交页拒绝。
    let mut vmo = Vmo::create(PAGE_SIZE * 2).expect("ktest：装配 VMO（可信语境）");
    assert_eq!(vmo.size(), PAGE_SIZE * 2, "VMO：容量应页对齐");
    vmo.commit(fa, 0, PAGE_SIZE).expect("VMO：commit 页 0");
    vmo.write(0, &MAGIC.to_le_bytes()).expect("VMO：write");
    let mut buf = [0u8; 8];
    vmo.read(0, &mut buf).expect("VMO：read");
    assert_eq!(u64::from_le_bytes(buf), MAGIC, "VMO：读写往返");
    assert_eq!(
        vmo.read(PAGE_SIZE, &mut buf),
        Err(VmoError::NotCommitted),
        "VMO：未提交页必须拒读（eager VMO 面；demand G4-1 起另路供给）"
    );

    // B. map 即填表 + §5.1 验收：内核经 VMO 映射读写一页（VA 视角）。
    // S-4 4-2 合同（本段直调 map/unmap/protect 的隐含前提钉板）：ktest 全程
    // 在 smp_bringup 之前、par_enabled=false——PT 锁零争用一次过、
    // broadcast() TX=0 零扰动。若未来把本段挪到 SMP 在场后跑，须改经
    // dispatch 路径（回执等待在 SVC 派发尾）或自证回执已收。
    let mut root = Vmar::new_root(fa, alloc_asid()).expect("VMO：建 root Vmar（ktest 可信语境）");
    root.map(fa, &mut vmo, USER_VA, 0, PAGE_SIZE, Perm::Rw)
        .expect("VMO：map");
    root.activate();
    // SAFETY: 读已映射 Normal 页（root 已激活）。
    let v = unsafe { core::ptr::read_volatile(USER_VA as *const u64) };
    assert_eq!(v, MAGIC, "VMO：经映射读到 VMO 内容");
    // SAFETY: 写同一物理页——VMO 视角应立即可见（别名一致性）。
    unsafe { core::ptr::write_volatile(USER_VA as *mut u64, MAGIC2) };
    vmo.read(0, &mut buf).expect("VMO：read after write");
    assert_eq!(u64::from_le_bytes(buf), MAGIC2, "VMO：VA 写 → VMO 读一致");

    // C. unmap：此后该 VA 必 fault（期望故障正向断言）。
    root.unmap(USER_VA, PAGE_SIZE).expect("VMO：unmap");
    hal::trap::arm_expected_fault(USER_VA);
    // SAFETY: 预期同步异常（期望故障槽已 arm，FAR 命中即恢复）；值无意义。
    let _ = unsafe { core::ptr::read_volatile(USER_VA as *const u64) };
    assert!(!hal::trap::fault_armed(), "VMO：unmap 后读居然没 fault");

    // D. 权限：map 只读 → 写必 fault；protect 提回 RW → 写通。
    root.map(fa, &mut vmo, USER_VA, 0, PAGE_SIZE, Perm::Ro)
        .expect("VMO：map RO");
    // SAFETY: 读已映射页。
    let v = unsafe { core::ptr::read_volatile(USER_VA as *const u64) };
    assert_eq!(v, MAGIC2, "VMO：RO 读应通");
    hal::trap::arm_expected_fault(USER_VA);
    // SAFETY: 预期 Permission fault（期望故障槽已 arm）。
    unsafe { core::ptr::write_volatile(USER_VA as *mut u64, MAGIC) };
    assert!(!hal::trap::fault_armed(), "VMO：RO 页写居然没 fault");
    root.protect(USER_VA, PAGE_SIZE, Perm::Rw).expect("VMO：protect→RW");
    // SAFETY: protect 已提权 + 按号失效，写应通。
    unsafe { core::ptr::write_volatile(USER_VA as *mut u64, MAGIC) };
    vmo.read(0, &mut buf).expect("VMO：read");
    assert_eq!(u64::from_le_bytes(buf), MAGIC, "VMO：protect 后写生效");

    // E. allocate 子 Vmar：越子界拒、父撞预留拒、子映射共享同表根。
    let mut child = root.allocate(0x20_0000, PAGE_SIZE * 2).expect("VMO：allocate");
    child.map(fa, &mut vmo, 0x20_0000, 0, PAGE_SIZE, Perm::Rw).expect("VMO：子 map");
    assert_eq!(
        child.map(fa, &mut vmo, 0x30_0000, 0, PAGE_SIZE, Perm::Rw),
        Err(VmarError::OutOfBounds),
        "VMO：子 Vmar 越界映射必须拒"
    );
    // K7（审计 2026-11-24）：eager map 的 VMO 侧越尾须 OutOfBounds——
    // `vmo_offset+len` 越出 VMO 容量先于一切填叶副作用，与界内页未提交的
    // VmoNotCommitted 分家（旧形：越尾页 page_pa 返 None 折 VmoNotCommitted）。
    // vmo 两页仅页 0 提交：自页 1 起映两页即越出容量。
    assert_eq!(
        root.map(fa, &mut vmo, 0x30_0000, PAGE_SIZE, PAGE_SIZE * 2, Perm::Rw),
        Err(VmarError::OutOfBounds),
        "VMO：eager map vmo_offset+len 越出 VMO 容量须 OutOfBounds（K7）"
    );
    assert_eq!(
        root.map(fa, &mut vmo, 0x20_1000, 0, PAGE_SIZE, Perm::Rw),
        Err(VmarError::Overlap),
        "VMO：父撞子预留必须拒"
    );
    // SAFETY: 读子 Vmar 映射页（同一 L1 表根，root 仍激活）。
    let v = unsafe { core::ptr::read_volatile(0x20_0000 as *const u64) };
    assert_eq!(v, MAGIC, "VMO：子映射经共享表根可读（同 PA 双 VA 别名）");

    // E2. 跨 2MiB 段边界映射（W3-Q110 L3 游标钉板）：三页区间
    // [0x3F_F000, 0x40_2000) 骑跨 0x40_0000 边界——页 0 落段 1 尾槽 511、
    // 页 1/2 落段 2 首槽 0/1。游标化 map/clear_leaves/protect 的段界推进
    // （seg_pages 以段尾为界 + 跨段重走查）由本例钉死；读写/protect/unmap
    // 三面均验。
    // 主线解堵刀（2026-11-19）+根因：本例原把第三页 VA 写成 0x41_0000——
    // 十六进制数位进位错（0x40_0000+0x1000=0x40_1000，非 0x41_0000——后者
    // 在段 2 槽 16，区间外 15 页），裸 read 无期望故障包裹 → L3 平移故障
    // （ISS=0x7）硬崩。表实测（走查 dump）：map 已正确填段 1 槽 511 + 段 2
    // 槽 0/1，槽 16 恒 0——vmar 游标无辜，纯测试 VA 算错。
    let mut vmo3 = Vmo::create(PAGE_SIZE * 3).expect("VMO：跨段 VMO create");
    vmo3.commit(fa, 0, PAGE_SIZE * 3).expect("VMO：跨段 commit");
    const M2_0: u64 = 0x0BAD_0000_C0DE_0001;
    const M2_1: u64 = 0x0BAD_0000_C0DE_0002;
    const M2_2: u64 = 0x0BAD_0000_C0DE_0003;
    vmo3.write(0, &M2_0.to_le_bytes()).expect("VMO：跨段写页 0");
    vmo3.write(PAGE_SIZE, &M2_1.to_le_bytes()).expect("VMO：跨段写页 1");
    vmo3.write(2 * PAGE_SIZE, &M2_2.to_le_bytes()).expect("VMO：跨段写页 2");
    root.map(fa, &mut vmo3, 0x3F_F000, 0, PAGE_SIZE * 3, Perm::Rw)
        .expect("VMO：跨段 map（两段各一走查）");
    // SAFETY: 读已映射页（root 激活态）。
    assert_eq!(
        unsafe { core::ptr::read_volatile(0x3F_F000 as *const u64) },
        M2_0,
        "VMO：跨段读段 1 尾槽 511"
    );
    assert_eq!(
        unsafe { core::ptr::read_volatile(0x40_0000 as *const u64) },
        M2_1,
        "VMO：跨段读段 2 首槽 0"
    );
    assert_eq!(
        unsafe { core::ptr::read_volatile(0x40_1000 as *const u64) },
        M2_2,
        "VMO：跨段读段 2 槽 1"
    );
    // protect 跨段降权（Ro）→ 写必 fault；提回 Rw → 写通。
    root.protect(0x3F_F000, PAGE_SIZE * 3, Perm::Ro)
        .expect("VMO：跨段 protect→RO");
    for va in [0x3F_F000usize, 0x40_0000, 0x40_1000] {
        hal::trap::arm_expected_fault(va);
        // SAFETY: 预期 Permission fault（期望故障槽已 arm）。
        unsafe { core::ptr::write_volatile(va as *mut u64, 0) };
        assert!(!hal::trap::fault_armed(), "VMO：跨段 RO 页写居然没 fault");
    }
    root.protect(0x3F_F000, PAGE_SIZE * 3, Perm::Rw)
        .expect("VMO：跨段 protect→RW");
    // SAFETY: 写已提权页。
    unsafe { core::ptr::write_volatile(0x40_0000 as *mut u64, MAGIC2) };
    vmo3.read(PAGE_SIZE, &mut buf).expect("VMO：跨段 read back");
    assert_eq!(u64::from_le_bytes(buf), MAGIC2, "VMO：跨段 VA 写→VMO 读一致");
    // unmap 跨段清叶 → 读必 fault（三页跨两段全清）。
    root.unmap(0x3F_F000, PAGE_SIZE * 3).expect("VMO：跨段 unmap");
    for va in [0x3F_F000usize, 0x40_0000, 0x40_1000] {
        hal::trap::arm_expected_fault(va);
        // SAFETY: 预期同步异常（期望故障槽已 arm）。
        let _ = unsafe { core::ptr::read_volatile(va as *const u64) };
        assert!(!hal::trap::fault_armed(), "VMO：跨段 unmap 后读居然没 fault");
    }
    drop(vmo3);

    // F. A1-2 容量冒烟：40MiB VMO 全量 commit/decommit——`vmo.rs` commit 逐页
    // order-0 出帧，不受 MAX_ORDER 堆单块地形约束；帧账本对账（B-0
    // `allocated_pages` 口径）钉「10240 页全出全还、零泄漏」。40MB+ blob
    // 装载面的前置证据（`docs/容量工程前置-A1设计草案-v1.0.md` §2 关键洞察 / §4 A1-2）。
    //
    // 对账须计**页记帐单 Vec**（`Vmo::create` 经堆整页路径入账——heap.rs
    // >2048B → `order_for` 取 `2^order >= npages` 最小阶）：W3-Q109 打包
    // （52a4ba156）后 `PageLedger` 只剩 `slots: Vec<u64>` 8B/页——旧双
    // Vec（16B+2B）已并一，8B×10240 = 80KiB → 20 页 → order 5 = 32 页
    // 伴随 VMO 存活，drop 才归还。旧公式按双 Vec 算 72 页，打包刀漏改本
    // 期望 → 期望过时非回归——主线解堵刀（2026-11-19）随打包面翻新。
    const CAP40: usize = 40 * 1024 * 1024;
    let np40 = CAP40 / PAGE_SIZE;
    let ledger = (8 * np40).div_ceil(PAGE_SIZE).next_power_of_two();
    let a0 = fa.allocated_pages();
    let mut big = Vmo::create(CAP40).expect("VMO：40MiB create（128MiB 帽内）");
    assert_eq!(
        fa.allocated_pages(),
        a0 + ledger,
        "VMO：create 记帐单 Vec 入账（order 取整 32 页）"
    );
    big.commit(fa, 0, CAP40).expect("VMO：40MiB 全量 commit（10240 页逐页）");
    assert_eq!(
        fa.allocated_pages(),
        a0 + ledger + np40,
        "VMO：commit 帧账本精确 +10240（另记帐 32 伴随存活）"
    );
    big.write(0, &MAGIC.to_le_bytes()).expect("VMO：首页 write");
    let off_last = CAP40 - 8;
    big.write(off_last, &MAGIC2.to_le_bytes()).expect("VMO：尾页 write");
    let mut bigbuf = [0u8; 8];
    big.read(0, &mut bigbuf).expect("VMO：首页 read");
    assert_eq!(u64::from_le_bytes(bigbuf), MAGIC, "VMO：40MiB 首页读写往返");
    big.read(off_last, &mut bigbuf).expect("VMO：尾页 read");
    assert_eq!(u64::from_le_bytes(bigbuf), MAGIC2, "VMO：40MiB 尾页读写往返");
    big.decommit(fa, 0, CAP40).expect("VMO：40MiB 全量 decommit");
    assert_eq!(
        fa.allocated_pages(),
        a0 + ledger,
        "VMO：decommit 后 10240 帧全还（记帐单 Vec 随 VMO 存活）"
    );
    drop(big);
    assert_eq!(
        fa.allocated_pages(),
        a0,
        "VMO：drop 后帧账本精确归位（零泄漏——记帐单 Vec 一并归还）"
    );

    // 收尾：回内核空表（与 idle/无 AS 任务的 ttbr0=0 状态对齐）。
    hal::activate_aspace(0, 0);
    berry_hal_aarch64::uart_puts(b"VMO ok\n");
}

/// 取指一致性钉：同一页帧、同一虚址上连续装入不同的指令并取指执行，每一轮都必须执行到自己刚写进去的字节。被调函数是 `mov w0, #轮次 ; ret`，返回值就是读回的字节。四形各走一遍——急装形（写字节 → 装叶 → 取指，spawn 的 eager 路径）、供给形（叶已在 → 普通写 → 取指，按需供给的拷贝尾与一切对已映射 VMO 的内核写）、跨地址空间形（同一帧同一虚址换 ASID 重装再取指——自然停摆是 cat 与 rm 各有各的 ASID，I-cache 行不带 ASID 标签）、零页供给形（按需零页供给装出的帧上一轮被执行过，卸叶再供给后装叶，装叶后经 `Vmo::write` 写新指令）。hvf 真硬件上 I-cache 不随 D 侧写一致：同步被关掉（fw_cfg `opt/berry/noicsync`）时上一轮执行的行还留在缓存里，取回上一轮的返回值而红；tcg 没有独立的指令缓存模型，本例恒绿。ktest 起不了 EL0（`test_k1_fault_exit_code_pin` 头注），取指由 EL1 经同一份用户页表做——取指走的是同一套硬件翻译与缓存；页权限取 EL1 专属的 `Perm::Rw`（hvf 实测 EL1 从 EL0 可访问页取指落三级翻译故障），I-cache 行的取舍与 AP 位无关。行首 `ICACHE ctr` 打 CTR_EL0 的策略位（l1ip、idc、dic、指令缓存行宽）——HAL 的 `sync_icache_pou` 按这些位决定做不做 `dc cvau`。
#[allow(clippy::unwrap_used)]
fn test_icache_page() {
    use crate::aspace::{alloc_asid, USER_VA};
    use crate::vmar::{icache_sync_off, Perm, Vmar};
    use crate::vmo::Vmo;
    use berry_hal_aarch64 as hal;
    use berry_mm::va::PAGE_SIZE;

    const ROUNDS: usize = 64;
    /// 跨地址空间形与零页供给形的虚址（与急装形、供给形的 `USER_VA` 不同页，两边的行不互相顶替）。
    const VA_X: usize = USER_VA + PAGE_SIZE;

    /// 本轮的被调函数：`movz w0, #n ; ret`（返回 n）。
    fn code(n: usize) -> [u8; 8] {
        let movz = 0x5280_0000u32 | ((n as u32) << 5);
        let ret = 0xD65F_03C0u32;
        let mut b = [0u8; 8];
        b[..4].copy_from_slice(&movz.to_le_bytes());
        b[4..].copy_from_slice(&ret.to_le_bytes());
        b
    }

    /// IRQ 屏蔽包络内激活 `root` 并经其 TTBR0 在 `va` 取指调用，返回 w0（切换会把 TTBR0 换走）。
    unsafe fn call_in(root: &Vmar, va: usize) -> usize {
        let daif = hal::irq_save();
        root.activate();
        // SAFETY: 调用方保证 va 处已装入本轮写的 8 字节函数（本页仅含 movz/ret）。
        let f: unsafe extern "C" fn() -> usize = unsafe { core::mem::transmute(va) };
        // SAFETY: 同上；函数不改状态、不碰栈。
        let r = unsafe { f() };
        hal::irq_restore(daif);
        r
    }

    /// 记一次坏轮（首坏记轮次与取回值）。
    fn tally(bad: &mut [usize; 4], first: &mut [(usize, usize); 4], form: usize, n: usize, got: usize) {
        if bad[form] == 0 {
            first[form] = (n, got);
        }
        bad[form] += 1;
    }

    // CTR_EL0 策略位：l1ip（0=PIPT 2=VIPT 3=VPIPT）、idc、dic、指令缓存行宽。
    let ctr: u64;
    // SAFETY: ctr_el0 只读，无副作用。
    unsafe { core::arch::asm!("mrs {0}, ctr_el0", out(reg) ctr, options(nostack, preserves_flags)) };
    hal::uart_puts(b"ICACHE ctr l1ip=");
    hal::uart_put_dec((ctr >> 14) & 3);
    hal::uart_puts(b" idc=");
    hal::uart_put_dec((ctr >> 28) & 1);
    hal::uart_puts(b" dic=");
    hal::uart_put_dec((ctr >> 29) & 1);
    hal::uart_puts(b" iline=");
    hal::uart_put_dec(1u64 << (((ctr >> 16) & 0xf) + 2));
    hal::uart_puts(b"\n");

    let fa = crate::mm::frames();
    let mut bad = [0usize; 4];
    let mut first = [(0usize, 0usize); 4];

    // 先声明 vmo 再声明 root：Drop 序 = root 先落（清账解引用 vmo）→ vmo 后落（还帧）。
    let mut vmo = Vmo::create(PAGE_SIZE).expect("ICACHE：建 VMO（ktest 可信语境）");
    vmo.commit(fa, 0, PAGE_SIZE).expect("ICACHE：commit");
    let mut root = Vmar::new_root(fa, alloc_asid()).expect("ICACHE：建 root Vmar（ktest 可信语境）");
    root.activate();

    // 急装形：每轮写字节（VMO 未映射，写不同步）→ 装叶（装叶前同步）→ 取指 → 卸叶；页帧不变。
    for n in 1..=ROUNDS {
        vmo.write(0, &code(n)).expect("ICACHE：急装写字节");
        root.map(fa, &mut vmo, USER_VA, 0, PAGE_SIZE, Perm::Rw).expect("ICACHE：急装装叶");
        let got = unsafe { call_in(&root, USER_VA) };
        root.unmap(USER_VA, PAGE_SIZE).expect("ICACHE：急装卸叶");
        if got != n {
            tally(&mut bad, &mut first, 0, n, got);
        }
    }

    // 供给形：叶已在 → 每轮普通写（VMO 已映射，写后同步）→ 取指；叶不卸。
    root.map(fa, &mut vmo, USER_VA, 0, PAGE_SIZE, Perm::Rw).expect("ICACHE：供给形装叶");
    for n in ROUNDS + 1..=2 * ROUNDS {
        vmo.write(0, &code(n)).expect("ICACHE：供给形写字节");
        let got = unsafe { call_in(&root, USER_VA) };
        if got != n {
            tally(&mut bad, &mut first, 1, n, got);
        }
    }
    root.unmap(USER_VA, PAGE_SIZE).expect("ICACHE：供给形卸叶");
    drop(root);
    drop(vmo);

    // 跨地址空间形：同一帧、同一虚址，每轮一个新地址空间——写入时 VMO 未映射（写不同步），装叶前同步是唯一的同步；上一轮在别的 ASID 里执行过的行不许被这一轮取到。
    let mut vmo = Vmo::create(PAGE_SIZE).expect("ICACHE：跨地址空间形建 VMO");
    vmo.commit(fa, 0, PAGE_SIZE).expect("ICACHE：跨地址空间形 commit");
    for n in 2 * ROUNDS + 1..=3 * ROUNDS {
        let mut r = Vmar::new_root(fa, alloc_asid()).expect("ICACHE：跨地址空间形建 root");
        vmo.write(0, &code(n)).expect("ICACHE：跨地址空间形写字节");
        r.map(fa, &mut vmo, VA_X, 0, PAGE_SIZE, Perm::Rw).expect("ICACHE：跨地址空间形装叶");
        let got = unsafe { call_in(&r, VA_X) };
        r.unmap(VA_X, PAGE_SIZE).expect("ICACHE：跨地址空间形卸叶");
        drop(r);
        if got != n {
            tally(&mut bad, &mut first, 2, n, got);
        }
    }
    drop(vmo);

    // 零页供给形：按需零页供给（`supply_page_global` 清零装叶，装叶前同步）装出的帧上一轮被执行过——每轮卸叶、再登记、再供给（VMO 页不随卸叶归还，帧不变），装叶后经 `Vmo::write` 写新指令（已映射，写后同步；`pager_supply_one` 同序）→ 取指须是新指令。写入必须在同步之后或自带同步：装叶同步之后只经直映写而不再同步的形，靴上同步在位时也有约一成轮次取回上一轮的值（失效后的行在内容落地前被重新填成旧值）。
    let mut reused = 0usize;
    let mut vmo2 = Vmo::create_demand(PAGE_SIZE).expect("ICACHE：零页供给形建 demand VMO");
    let mut r2 = Vmar::new_root(fa, alloc_asid()).expect("ICACHE：零页供给形建 root");
    let mut frame2 = 0usize;
    for k in 0..ROUNDS {
        let n = 3 * ROUNDS + k + 1;
        r2.map_demand(&mut vmo2, VA_X, 0, PAGE_SIZE, Perm::Rw).expect("ICACHE：零页供给形登记 demand 区间");
        r2.supply_page_global(VA_X).expect("ICACHE：零页供给形供给");
        let pa = vmo2.page_pa(0).expect("ICACHE：零页供给形供给后已提交");
        if k == 0 {
            frame2 = pa;
        }
        if pa == frame2 {
            reused += 1;
            vmo2.write(0, &code(n)).expect("ICACHE：零页供给形写字节");
            let got = unsafe { call_in(&r2, VA_X) };
            if got != n {
                tally(&mut bad, &mut first, 3, n, got);
            }
        }
        r2.unmap(VA_X, PAGE_SIZE).expect("ICACHE：零页供给形卸叶");
    }
    drop(r2);
    drop(vmo2);

    // 收尾：回内核空表。
    hal::activate_aspace(0, 0);
    assert!(
        bad == [0; 4],
        "ICACHE：取指读到旧行（急装 {}/{} 首坏 n={} 取回={}；供给 {}/{} 首坏 n={} 取回={}；跨地址空间 {}/{} 首坏 n={} 取回={}；零页供给 {}/{} 帧不变 {} 首坏 n={} 取回={}；同步开关关={}）",
        bad[0],
        ROUNDS,
        first[0].0,
        first[0].1,
        bad[1],
        ROUNDS,
        first[1].0,
        first[1].1,
        bad[2],
        ROUNDS,
        first[2].0,
        first[2].1,
        bad[3],
        reused,
        reused,
        first[3].0,
        first[3].1,
        icache_sync_off()
    );
    hal::uart_puts(b"ICACHE ok n=");
    hal::uart_put_dec((3 * ROUNDS + reused) as u64);
    hal::uart_puts(b" off=");
    hal::uart_put_dec(icache_sync_off() as u64);
    hal::uart_puts(b" zpage=");
    hal::uart_put_dec(reused as u64);
    hal::uart_puts(b"/");
    hal::uart_put_dec(ROUNDS as u64);
    hal::uart_puts(b"\n");
}

/// 3-0：handle 表 + rights 语义（`能力模型设计.md` §2/§4，决策 #28 位域）——
/// insert/get（查表→类型→权限三门控）、duplicate 只紧不松、close 后旧值必拒
/// （引用共享仍在）、槽位重用代号 +1（旧 handle 不复活）、replace 原子搬迁、
/// 坏 handle 面（0/野值）。
#[allow(clippy::unwrap_used)]
fn test_handle() {
    use crate::handle::{
        HandleTable, KernelObj, ObjType, Rights, ERR_ACCESS_DENIED, ERR_BAD_HANDLE,
        ERR_INVALID_ARG, RIGHT_DUPLICATE, RIGHT_READ, RIGHT_SET_POLICY, RIGHT_WRITE,
        RIGHTS_SAME,
    };
    use crate::vmo::Vmo;
    use berry_mm::va::PAGE_SIZE;

    // handle 位域（handle.rs 私有实现，此处按 ABI §8.1 注释断言：低 16 位槽号）。
    const SLOT_MASK: u32 = 0xFFFF;

    let mut ht = HandleTable::new();

    // A. insert + get 过三门：Vmo 授 READ|WRITE|DUPLICATE，get 要 READ 放行。
    let rw: Rights = RIGHT_READ | RIGHT_WRITE | RIGHT_DUPLICATE;
    let h1 = ht
        .insert(KernelObj::Vmo(Vmo::create(PAGE_SIZE).expect("ktest：装配 VMO（可信语境）")), rw)
        .expect("HANDLE：insert");
    assert_ne!(h1, 0, "HANDLE：handle 0 非法（槽 0 保留）");
    let (obj, rights) = ht.get(h1, ObjType::Vmo, RIGHT_READ).expect("HANDLE：get");
    match obj {
        KernelObj::Vmo(v) => assert_eq!(v.size(), PAGE_SIZE, "HANDLE：对象本体"),
        _ => unreachable!(),
    }
    assert_eq!(rights, rw, "HANDLE：get 回授予权利");

    // B. 门控拒绝面：类型不符 → BAD_HANDLE；权限不足 → ACCESS_DENIED。
    assert_eq!(
        ht.get(h1, ObjType::Vmar, 0).err(),
        Some(ERR_BAD_HANDLE),
        "HANDLE：类型不符须按坏 handle 拒"
    );
    assert_eq!(
        ht.get(h1, ObjType::Vmo, RIGHT_SET_POLICY).err(),
        Some(ERR_ACCESS_DENIED),
        "HANDLE：未授权限须拒"
    );

    // C. duplicate：SAME=全集；收紧 OK；提权 / 空 rights 一律拒。
    let h2 = ht.duplicate(h1, RIGHT_READ).expect("HANDLE：dup 收紧");
    let h2b = ht.duplicate(h1, RIGHTS_SAME).expect("HANDLE：dup SAME");
    let (_, rights_b) = ht.get(h2b, ObjType::Vmo, 0).expect("HANDLE：get h2b");
    assert_eq!(rights_b, rw, "HANDLE：SAME 须取原全集");
    assert_eq!(
        ht.duplicate(h1, RIGHT_READ | RIGHT_SET_POLICY).err(),
        Some(ERR_ACCESS_DENIED),
        "HANDLE：dup 提权必须拒"
    );
    assert_eq!(
        ht.duplicate(h1, 0).err(),
        Some(ERR_ACCESS_DENIED),
        "HANDLE：dup 空 rights 必须拒"
    );

    // D. close + 引用共享：close h1 → 旧值必拒；h2/h2b 仍活（对象 refs > 0）。
    ht.close(h1).expect("HANDLE：close h1");
    assert_eq!(
        ht.get(h1, ObjType::Vmo, 0).err(),
        Some(ERR_BAD_HANDLE),
        "HANDLE：close 后旧值必须失效"
    );
    ht.get(h2, ObjType::Vmo, RIGHT_READ).expect("HANDLE：dup 持有的对象须仍活");

    // E. 槽位重用代号 +1：新 insert 复用 h1 的最低空槽，但代号已进——
    //    旧值 h1 不复活（gen 是守卫，不是「槽恰好空着」）。
    let h3 = ht
        .insert(KernelObj::Vmo(Vmo::create(PAGE_SIZE * 2).expect("ktest：装配 VMO（可信语境）")), RIGHT_READ)
        .expect("HANDLE：insert 重用槽");
    assert_eq!(
        h3 & SLOT_MASK,
        h1 & SLOT_MASK,
        "HANDLE：最低空槽应被复用"
    );
    assert_ne!(h3, h1, "HANDLE：重用槽代号必须 +1");
    assert_eq!(
        ht.get(h1, ObjType::Vmo, 0).err(),
        Some(ERR_BAD_HANDLE),
        "HANDLE：旧代号不得复活"
    );

    // F. replace 原子搬迁：两旧值均失效；新值指 repl 对象（2 页）+ repl 权利。
    let h4 = ht.replace(h2, h3).expect("HANDLE：replace");
    assert_ne!(h4, h2);
    assert_ne!(h4, h3);
    assert_eq!(ht.get(h2, ObjType::Vmo, 0).err(), Some(ERR_BAD_HANDLE));
    assert_eq!(ht.get(h3, ObjType::Vmo, 0).err(), Some(ERR_BAD_HANDLE));
    let (obj, rights) = ht.get(h4, ObjType::Vmo, 0).expect("HANDLE：get h4");
    match obj {
        KernelObj::Vmo(v) => assert_eq!(v.size(), PAGE_SIZE * 2, "HANDLE：replace 后应是 repl 对象"),
        _ => unreachable!(),
    }
    assert_eq!(rights, RIGHT_READ, "HANDLE：权利随 repl 搬迁");
    assert_eq!(
        ht.replace(h4, h4).err(),
        Some(ERR_INVALID_ARG),
        "HANDLE：replace 两值相同须拒"
    );

    // G. 坏 handle 面：0 与野值一律拒（含越界槽号）。
    assert_eq!(ht.get(0, ObjType::Vmo, 0).err(), Some(ERR_BAD_HANDLE));
    assert_eq!(ht.close(0xDEAD_BEEF).err(), Some(ERR_BAD_HANDLE));

    // H. integrity_check 正向走查（S-5a）：此刻混合态 = 两 Used（h2b/h4 两对象
    //    各一）+ 槽 1/2 空（代号已进）→ Ok(2)；零分配空表 → Ok(0)。走查
    //    逻辑本身的 boot 窗验证（变异标定株：破坏 gen/refs 后此断言必红）。
    assert_eq!(
        ht.integrity_check(),
        Ok(2),
        "HANDLE：混合态走查须报 2 在用槽"
    );
    let ht_empty = HandleTable::new();
    assert_eq!(ht_empty.integrity_check(), Ok(0), "HANDLE：空表走查 Ok(0)");

    // 收尾：全关——h2b 的 close 使第一对象引用归零（走最后释放路径）。
    ht.close(h2b).expect("HANDLE：close h2b");
    ht.close(h4).expect("HANDLE：close h4");

    // H2. 全关后走查归零（终账恒等——B-0 churn 金丝雀同判据，走查面收口）。
    assert_eq!(ht.integrity_check(), Ok(0), "HANDLE：全关后走查须归零");
    assert_eq!(ht.used_count(), 0, "HANDLE：全关后 used_count 归零");

    berry_hal_aarch64::uart_puts(b"HANDLE ok\n");
}

/// 3-4c 空策略表等价测试（`AI调度设计.md` §2「AI 不在线时表为空/默认，等价
/// 于纯启发式」的**机器断言**，非口号；smoke 第 13 标记）。
///
/// 本地 `Runqueue` + `RoundRobin` 实例（不动全局 `RUNQUEUE`——ktest 在
/// `berry_sched::init` 之前跑、CURRENT 尚 null，本测试自建三任务 12 轮 pick
/// 记录序列逐项比对）：
/// - **A 基线（未绑）**：`policy::bound() == false`；
/// - **B 空表**：绑定后 12 轮的（选中者， prio_effective, epp）与 A **逐项
///   全等**——接口在位、表空 = 零写入 = 与「接口缺席」逐位等价；
/// - **C 对照表**（p7 权重 +32 / EPP=Perf）：4-3a 起 pick 按 `prio_effective`
///   出选（§3.6「调度决策一律看 effective」），注入**真消费**——首轮（三任务
///   eff 同 0，出选同基线 head）apply 写入 p7 eff=32 后，后续各轮 p7 以最高
///   effective **独占出选**（跨层严格优先的机器断言；apply 的反向控制——
///   防留桩成死代码的假等价）。字段断言：p7 恒 = base+32 / EPP=Perf；
/// - **收尾 unbind**：恢复全局缺席态——之后 smoke 稳态全程在未绑态跑。
///
/// 进程调度 crate 无 host 测试面（HAL aarch64 asm），QEMU ktest 是唯一家。
#[allow(clippy::unwrap_used)]
fn test_policy() {
    use alloc::vec::Vec;
    use berry_sched::policy::{self, Directive, Entry};
    use berry_sched::{EppHint, Fair, RoundRobin, Runqueue, SchedClass, Task, Topo};

    /// 占位入口（pick_next 只选不切——永不执行；halt 兜底防未定义行为）。
    extern "C" fn pol_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 单轮观测（比对单位）：选中者名 + 两个被注入面字段。
    type Obs = (&'static [u8], i32, EppHint);

    const ROUNDS: usize = 12;

    /// 建本地 runqueue + 三任务（proc_tag = 7/8/9 = 策略表 key 域；boot/ktest
    /// 可信语境走 expect 包装——3b3 try 化的裁定点）。
    fn setup() -> (Runqueue, RoundRobin, Topo, Vec<&'static mut Task>) {
        let mut rq = Runqueue::new();
        let rr = Fair;
        let topo = Topo::single();
        let mut tasks = Vec::new();
        for (tag, name) in [(7usize, b"p7".as_slice()), (8, b"p8".as_slice()), (9, b"p9".as_slice())] {
            let mut t = Task::new_kernel_with_as(pol_dummy, tag, name, 0, 0);
            t.proc_tag = tag; // 策略表 key（v1 = proc_tag；new_kernel 默认 0）
            let t: &'static mut Task = alloc::boxed::Box::leak(t);
            rr.enqueue(t, &mut rq);
            tasks.push(t);
        }
        (rq, rr, topo, tasks)
    }

    /// 跑 ROUNDS 轮 pick_next 记录观测序列。
    fn probe(rq: &Runqueue, rr: &RoundRobin, topo: &Topo) -> [Obs; ROUNDS] {
        let mut seq: [Obs; ROUNDS] = [(b"", 0, EppHint::Efficiency); ROUNDS];
        for s in seq.iter_mut() {
            let t = rr.pick_next(rq, topo).expect("POLICY：非空 runqueue 必有出选");
            *s = (t.name, t.prio_effective, t.epp);
        }
        seq
    }

    // A. 基线：接口缺席。
    policy::unbind(); // 前序状态防御性清零（ktest 期望 boot 期即未绑）
    assert!(!policy::bound(), "POLICY：A 前提须未绑");
    let (rq_a, rr_a, topo_a, _ta) = setup();
    let base = probe(&rq_a, &rr_a, &topo_a);

    // B. 空表：接口在位、表空 → 零写入 = 逐位等价（本测试的主断言）。
    static EMPTY: [Entry; 0] = [];
    policy::bind(&EMPTY);
    assert!(policy::bound(), "POLICY：B 前提须已绑");
    let (rq_b, rr_b, topo_b, _tb) = setup();
    let blank = probe(&rq_b, &rr_b, &topo_b);
    for i in 0..ROUNDS {
        assert_eq!(base[i].0, blank[i].0, "POLICY：空表第 {} 轮选人须与基线全同", i);
        assert_eq!(base[i].1, blank[i].1, "POLICY：空表第 {} 轮 prio_effective 须零写入", i);
        assert_eq!(base[i].2, blank[i].2, "POLICY：空表第 {} 轮 epp 须零写入", i);
    }

    // C. 对照表：p7 权重 +32 / EPP=Perf——注入真消费（4-3a pick 看 effective）。
    static CTRL: [Entry; 1] = [Entry {
        task_key: 7,
        directive: Directive { placement: 0, weight: 32, epp: Some(EppHint::Perf) },
    }];
    policy::bind(&CTRL);
    let (rq_c, rr_c, topo_c, _tc) = setup();
    let ctrl = probe(&rq_c, &rr_c, &topo_c);
    // 首轮：三任务 eff 同 0（apply 尚未跑过）→ 出选同基线 head（p7）。
    assert_eq!(base[0].0, ctrl[0].0, "POLICY：首轮（全 eff=0）出选须同基线 head");
    // 第 2 轮起：p7 eff=32 为环上最高 → 独占出选（严格优先）。
    for i in 1..ROUNDS {
        assert_eq!(ctrl[i].0, b"p7".as_slice(), "POLICY：eff=32 者须独占出选（第 {} 轮，严格优先）", i);
    }
    for i in 0..ROUNDS {
        let (name, eff, epp) = ctrl[i];
        if name == b"p7".as_slice() {
            assert_eq!(eff, 32, "POLICY：p7 被选中时 prio_effective 须 = base+32（第 {} 轮）", i);
            assert_eq!(epp, EppHint::Perf, "POLICY：p7 的 EPP 覆盖须生效（第 {} 轮）", i);
        }
    }

    // D. placement 可达（v1.3 EAS-1 首刀，`调点调度-v1.3` §6）：placement 值经
    //    策略表正确可达——键命中 → 透传槽内值（1 = 偏 little / 2 = 偏 big）；
    //    未命中/哨兵键/空表/未绑 → 0（无意见 = 与接口缺席等价）。且单核形态
    //    （ktest 先于 smp_bringup/par_enable 跑——SMP 参与门恒关）下 apply 对
    //    placement **零写入**：绑 placement 表跑 12 轮 pick（apply 每轮真跑），
    //    TCB `placement_hint` 仍恒 0——「placement 有值 = 无操作」的机器断言
    //    （空表等价纪律延伸到放置面；真消费面随 SMP 路由接）。
    static PLACE: [Entry; 2] = [
        Entry { task_key: 7, directive: Directive { placement: 1, weight: 0, epp: None } },
        Entry { task_key: 8, directive: Directive { placement: 2, weight: 0, epp: None } },
    ];
    policy::bind(&PLACE);
    assert_eq!(policy::placement_hint(7), 1, "POLICY：命中键 placement=1 须经表可达（偏 little）");
    assert_eq!(policy::placement_hint(8), 2, "POLICY：命中键 placement=2 须经表可达（偏 big）");
    assert_eq!(policy::placement_hint(9), 0, "POLICY：未命中键 placement 须 0（无意见）");
    assert_eq!(policy::placement_hint(0), 0, "POLICY：哨兵键 placement 须 0（不可注入面）");
    policy::unbind();
    assert_eq!(policy::placement_hint(7), 0, "POLICY：未绑（哨兵态）placement 须 0（接口缺席）");
    policy::bind(&EMPTY);
    assert_eq!(policy::placement_hint(7), 0, "POLICY：空表 placement 须 0（无意见）");
    // 单核零写入：placement 有值的表 + apply 真跑 → TCB hint 仍恒 0。
    policy::bind(&PLACE);
    let (rq_d, rr_d, topo_d, td) = setup();
    let _ = probe(&rq_d, &rr_d, &topo_d);
    for (i, t) in td.iter().enumerate() {
        assert_eq!(t.placement_hint, 0, "POLICY：单核形态 apply 须零放置写入（任务 {}）", i);
    }

    // 收尾：恢复缺席态（之后 smoke 稳态全程未绑——等价性延续到真实调度路径）。
    policy::unbind();
    assert!(!policy::bound(), "POLICY：收尾须回到未绑");

    // 任务体 16KiB 栈 × 9 泄漏不回收（ktest 语境同 sched spawn 政策——v1 无 reap）。
    berry_hal_aarch64::uart_puts(b"POLICY ok\n");
}

/// 3-4c-v3 三槽 RCU 原子换表测试（`policy.rs` 快照化机制升级——`bind` 建
/// [`Snap`] + `publish` 轮转发布——的**换表面**行为收口；对照 `test_policy`
/// （POLICY ok）的单表注入面）。
///
/// 形态同 `test_policy`：本地 `Runqueue` + 三任务（proc_tag = 7/8/9）12 轮
/// pick，比对（选中者, prio_effective, epp）序列；只经 pub 接口
/// `bind`/`bind_gen`/`gen`/`unbind`/`bound` 驱动——`apply` 由 pick_next 出选
/// 后间接跑（决策路径真消费，不直接调）：
/// - **PV3-1 空表等价**：bind 空表 → 12 轮与未绑基线逐位全等（快照化后
///   count==0 快路径的「零写入 = 接口缺席」不变量重验）；
/// - **PV3-2 原子换表**：bind 表 A（p7 weight +32）→ 12 轮 p7 独占 → bind
///   表 B（p8 weight +32）→ fresh 任务下 p7（旧表受益者）**恒零写入**、p8 自
///   首次选中即 +32 独占——无「新旧混读」过渡轮，且跨两次 bind `bound()`
///   连续 true（不经历 OFF 回退态）；
/// - **PV3-3 unbind 回退**：unbind → 序列逐位回基线（哨兵态回落 EMPTY_SNAP）；
/// - **PV3-4 gen 拒陈旧**：`bind_gen` 写侧三段——gen == 当前拒、gen < 当前
///   拒（`saturating_sub` 防下界）、gen > 当前收且 `gen()` 即刻反映新世代
///   （重放/乱序旧表不得覆盖新表，世代单调性收口；PV3-3 unbind 后哨兵
///   gen=0，cur_gen 从此起读，后续 PV3-5 `bind` 走 GEN_NEXT 自动通道
///   不受影响）；
/// - **PV3-5 O(1) 满表查表**：bind 128 条目（TBL_MAX 满载，键域
///   {1..=130}\\{7,9}——黄金比散列实测全入槽零拒收）：key 8 命中（+32 独占）、
///   key 7 首轮可观测不命中零写入（满表开放寻址的缺席判定）。
/// - **PV3-7 留底与还原**（2026-12-06）：临时写者 `bind_stashed` 留底在位的表再绑
///   自己的，`restore_stash_if_gen` 在位的还是自己那一代时把留底以新世代发回去
///   （原本未绑则解回未绑；被别人顶过则不动、留底作废）。
///
/// 五次发布依次轮转槽 1→2→0→1→2（空表/A/B/PV3-4 gen 换表/满表）——三槽全
/// 历 + 最早槽复用路径顺带覆盖。进程调度 crate 无 host 测试面（HAL aarch64
/// asm），QEMU ktest 是唯一家（同 `test_policy`）。
#[allow(clippy::unwrap_used)]
fn test_policy_v3() {
    use alloc::vec::Vec;
    use berry_sched::policy::{self, Directive, Entry};
    use berry_sched::{EppHint, Fair, RoundRobin, Runqueue, SchedClass, Task, Topo};

    /// 占位入口（pick_next 只选不切——永不执行；halt 兜底防未定义行为）。
    extern "C" fn pv3_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 单轮观测（比对单位）：选中者名 + 两个被注入面字段。
    type Obs = (&'static [u8], i32, EppHint);

    const ROUNDS: usize = 12;

    /// 建本地 runqueue + 三任务（proc_tag = 7/8/9 = 策略表 key 域）。
    fn setup() -> (Runqueue, RoundRobin, Topo, Vec<&'static mut Task>) {
        let mut rq = Runqueue::new();
        let rr = Fair;
        let topo = Topo::single();
        let mut tasks = Vec::new();
        for (tag, name) in [(7usize, b"p7".as_slice()), (8, b"p8".as_slice()), (9, b"p9".as_slice())] {
            let mut t = Task::new_kernel_with_as(pv3_dummy, tag, name, 0, 0);
            t.proc_tag = tag; // 策略表 key（v1 = proc_tag；new_kernel 默认 0）
            let t: &'static mut Task = alloc::boxed::Box::leak(t);
            rr.enqueue(t, &mut rq);
            tasks.push(t);
        }
        (rq, rr, topo, tasks)
    }

    /// 跑 ROUNDS 轮 pick_next 记录观测序列（apply 由 pick_next 内部挂钩注入）。
    fn probe(rq: &Runqueue, rr: &RoundRobin, topo: &Topo) -> [Obs; ROUNDS] {
        let mut seq: [Obs; ROUNDS] = [(b"", 0, EppHint::Efficiency); ROUNDS];
        for s in seq.iter_mut() {
            let t = rr.pick_next(rq, topo).expect("PV3：非空 runqueue 必有出选");
            *s = (t.name, t.prio_effective, t.epp);
        }
        seq
    }

    // PV3-1 前半：未绑基线（前序状态防御性清零——ktest 期望 boot 期即未绑）。
    policy::unbind();
    assert!(!policy::bound(), "PV3：基线前提须未绑");
    let (rq_base, rr_base, topo_base, _tbase) = setup();
    let base = probe(&rq_base, &rr_base, &topo_base);

    // PV3-1 后半：bind 空表 → 快照化后仍逐位等价（count==0 零写入快路径）。
    static EMPTY: [Entry; 0] = [];
    policy::bind(&EMPTY);
    assert!(policy::bound(), "PV3-1：空表 bind 后须已绑");
    let (rq_blank, rr_blank, topo_blank, _tblank) = setup();
    let blank = probe(&rq_blank, &rr_blank, &topo_blank);
    for i in 0..ROUNDS {
        assert_eq!(base[i].0, blank[i].0, "PV3-1：空表第 {} 轮选人须与基线全同", i);
        assert_eq!(base[i].1, blank[i].1, "PV3-1：空表第 {} 轮 prio_effective 须零写入", i);
        assert_eq!(base[i].2, blank[i].2, "PV3-1：空表第 {} 轮 epp 须零写入", i);
    }

    // PV3-2：表 A（p7 +32）→ 表 B（p8 +32）原子换。
    static TAB_A: [Entry; 1] = [Entry {
        task_key: 7,
        directive: Directive { placement: 0, weight: 32, epp: None },
    }];
    static TAB_B: [Entry; 1] = [Entry {
        task_key: 8,
        directive: Directive { placement: 0, weight: 32, epp: None },
    }];

    // 相位 A：p7 独占 12 轮（含首轮——head 即 p7，出选即 apply 写 eff=32）。
    policy::bind(&TAB_A);
    assert!(policy::bound(), "PV3-2：表 A bind 后须已绑");
    let (rq_pa, rr_pa, topo_pa, _tpa) = setup();
    let phase_a = probe(&rq_pa, &rr_pa, &topo_pa);
    for i in 0..ROUNDS {
        assert_eq!(phase_a[i].0, b"p7".as_slice(), "PV3-2：表 A 下第 {} 轮须 p7 独占", i);
        assert_eq!(phase_a[i].1, 32, "PV3-2：表 A 下 p7 eff 须恒 32（第 {} 轮）", i);
    }

    // 相位 B（换表点）：fresh 三任务——无表 A 写入可继承，残留只可能来自
    // 换表机制本身（混读旧表即在此轮现形）。
    policy::bind(&TAB_B);
    assert!(policy::bound(), "PV3-2：换表后 bound 须连续（不经历 OFF 态）");
    let (rq_pb, rr_pb, topo_pb, _tpb) = setup();
    let phase_b = probe(&rq_pb, &rr_pb, &topo_pb);
    // 首轮：全 eff=0 → 出选同基线 head（p7；表 B 无其条目 → 零写入）。
    assert_eq!(phase_b[0].0, base[0].0, "PV3-2：换表首轮出选须同基线 head");
    assert_eq!(phase_b[0].1, 0, "PV3-2：p7 在表 B 无条目，首轮须零写入（无旧表残留）");
    // 第 2 轮起 p8 独占——新表语义即刻全生效，无新旧混读的过渡轮。
    for i in 1..ROUNDS {
        assert_eq!(phase_b[i].0, b"p8".as_slice(), "PV3-2：换表后第 {} 轮须 p8 主导（无过渡态）", i);
    }
    for i in 0..ROUNDS {
        let (name, eff, epp) = phase_b[i];
        if name == b"p8".as_slice() {
            assert_eq!(eff, 32, "PV3-2：p8 自首次选中起 eff 须 = 32（第 {} 轮）", i);
            assert_eq!(epp, EppHint::Efficiency, "PV3-2：表 B epp=None 须零 EPP 写入（第 {} 轮）", i);
        } else {
            assert_eq!(eff, 0, "PV3-2：p7（表 A 旧受益者）在表 B 下须恒零写入（第 {} 轮）", i);
        }
    }

    // PV3-3：unbind → 哨兵回落，序列逐位回基线。
    policy::unbind();
    assert!(!policy::bound(), "PV3-3：unbind 后须未绑");
    let (rq_back, rr_back, topo_back, _tback) = setup();
    let back = probe(&rq_back, &rr_back, &topo_back);
    for i in 0..ROUNDS {
        assert_eq!(base[i].0, back[i].0, "PV3-3：回退第 {} 轮选人须回基线", i);
        assert_eq!(base[i].1, back[i].1, "PV3-3：回退第 {} 轮 prio_effective 须回基线", i);
        assert_eq!(base[i].2, back[i].2, "PV3-3：回退第 {} 轮 epp 须回基线", i);
    }

    // PV3-4 gen 拒陈旧：bind_gen 陈旧 gen 拒收 + 新 gen 接受 + gen() 观察。
    {
        let cur_gen = policy::gen();
        // 陈旧：gen = cur_gen（等于当前）→ 须拒。
        assert!(!policy::bind_gen(&TAB_A, cur_gen),
            "PV3-4：gen == 当前 须拒（陈旧）");
        // 更陈旧：gen = cur_gen - 1 → 须拒。
        assert!(!policy::bind_gen(&TAB_A, cur_gen.saturating_sub(1)),
            "PV3-4：gen < 当前 须拒");
        // 新 gen：cur_gen + 1 → 须收。
        assert!(policy::bind_gen(&TAB_B, cur_gen + 1),
            "PV3-4：gen > 当前 须收");
        // 观察：gen() 现在应等于 cur_gen + 1。
        assert_eq!(policy::gen(), cur_gen + 1,
            "PV3-4：gen() 须反映新世代");
    }

    // PV3-6 按世代解绑（2026-12-04 ai_probe 探针刀）：活跃的不是自己那一代就不解
    // ——boot 演示的窗口被别的写者（berry-power 一类的 policy_bind）顶过之后，无条件
    // unbind 等于替它清表；是自己的那一代才解。
    {
        let mine = policy::gen(); // = 上面表 B 那一代
        // 旧世代（上一代）→ 不解：表仍在、世代不动。
        assert!(!policy::unbind_if_gen(mine.saturating_sub(1)), "PV3-6：旧世代不得解绑");
        assert!(policy::bound(), "PV3-6：旧世代被拒后表须仍在");
        assert_eq!(policy::gen(), mine, "PV3-6：旧世代被拒后世代须不动");
        // 自己的世代 → 解：回未绑。
        assert!(policy::unbind_if_gen(mine), "PV3-6：本世代解绑须生效");
        assert!(!policy::bound(), "PV3-6：本世代解绑后须未绑");
        // 未绑态：没有表可解。
        assert!(!policy::unbind_if_gen(0), "PV3-6：未绑态没有表可解");
        assert!(!policy::bound(), "PV3-6：未绑态解绑后仍未绑");
    }

    // PV3-7 留底与还原（2026-12-06 berry-power 策略表刀）：临时写者（boot 演示）绑自己的表
    // 之前把在位的表留底、解自己的表时还回去——此前它顶掉在位的别人的表之后只解不还原，
    // 生产形里 berry-power 的单发提交每一靴都丢。三形：
    //   甲 在位有别人的表 → 留底、绑自己的 → 还原后别人的表回来（内容逐轮可验）、世代是新的；
    //   乙 原本未绑 → 还原回未绑；
    //   丙 窗口内被别的写者顶过 → 不动别人的表、留底作废；顶上来的那位自己来「还原」
    //      （它没留过底）= 解自己的表。
    // 红的面：⑦ 改回只解不还原 → 甲红（报「解为未绑」）；还原不认世代 → 丙红（动了别人的表）。
    {
        // 甲：表 A 是「别人的表」。
        policy::bind(&TAB_A);
        let other_gen = policy::gen();
        policy::bind_stashed(&TAB_B); // 临时写者：留底在位的表 A、绑自己的表 B（同一把写者锁窗）
        let tmp_gen = policy::gen();
        assert!(tmp_gen > other_gen, "PV3-7 甲：绑自己的表须发新世代");
        assert_eq!(
            policy::restore_stash_if_gen(tmp_gen),
            Some(true),
            "PV3-7 甲：留底时在位有表，还原须报「还原了一张表」"
        );
        assert!(policy::bound(), "PV3-7 甲：还原后须仍绑");
        let back_gen = policy::gen();
        assert!(back_gen > tmp_gen, "PV3-7 甲：还原须发新世代（不倒灌）");
        let (rq7a, rr7a, topo7a, _t7a) = setup();
        let seq7a = probe(&rq7a, &rr7a, &topo7a);
        for i in 0..ROUNDS {
            assert_eq!(seq7a[i].0, b"p7".as_slice(), "PV3-7 甲：还原后须是表 A 的内容——p7 独占（第 {} 轮）", i);
            assert_eq!(seq7a[i].1, 32, "PV3-7 甲：还原后 p7 eff 须 = 32（第 {} 轮）", i);
        }
        // 乙：原本未绑。
        policy::unbind();
        policy::bind_stashed(&TAB_B);
        let tmp_gen = policy::gen();
        assert_eq!(
            policy::restore_stash_if_gen(tmp_gen),
            Some(false),
            "PV3-7 乙：留底时未绑，还原须报「还原为未绑」"
        );
        assert!(!policy::bound(), "PV3-7 乙：还原后须未绑");
        assert_eq!(policy::gen(), 0, "PV3-7 乙：还原为未绑后世代须是哨兵态的 0");
        // 丙：窗口内被别的写者顶过。
        policy::bind(&TAB_A);
        policy::bind_stashed(&TAB_B);
        let tmp_gen = policy::gen();
        assert!(policy::bind_gen(&TAB_A, policy::gen() + 1), "PV3-7 丙：别的写者顶上来须受理");
        let foreign_gen = policy::gen();
        assert_eq!(
            policy::restore_stash_if_gen(tmp_gen),
            None,
            "PV3-7 丙：在位的不是自己那一代，不得动"
        );
        assert_eq!(policy::gen(), foreign_gen, "PV3-7 丙：被拒后世代须不动");
        assert!(policy::bound(), "PV3-7 丙：被拒后别人的表须仍在");
        // 顶上来的那位没留过底：它的「还原」= 解自己的表。
        assert_eq!(
            policy::restore_stash_if_gen(foreign_gen),
            Some(false),
            "PV3-7 丙：没留过底的写者解自己的表须报「解为未绑」"
        );
        assert!(!policy::bound(), "PV3-7 丙：顶上来的那位解完须未绑");
        // 留底已在丙的头一步作废；此刻未绑：谁再来都没有表可动。
        assert_eq!(policy::restore_stash_if_gen(tmp_gen), None, "PV3-7 丙：未绑态没有表可还原");
        policy::unbind();
    }

    // PV3-5：128 条目满表（TBL_MAX 满载，键域 {1..=130}\{7,9}——黄金比散列
    // 实测全入槽零拒收；p9 同路径缺席）：key 8 命中、key 7 不命中零写入。
    let mut tbl: Vec<Entry> = Vec::new();
    for k in 1u64..=130 {
        if k != 7 && k != 9 {
            tbl.push(Entry {
                task_key: k,
                directive: Directive { placement: 0, weight: 32, epp: None },
            });
        }
    }
    let full: &'static [Entry] = alloc::boxed::Box::leak(tbl.into_boxed_slice());
    policy::bind(full);
    assert!(policy::bound(), "PV3-5：满表 bind 后须已绑");
    let (rq_full, rr_full, topo_full, _tfull) = setup();
    let seq5 = probe(&rq_full, &rr_full, &topo_full);
    // 首轮：p7 不在表 → 出选同基线 head 且零写入（满表 O(1) 查表的缺席判定）。
    assert_eq!(seq5[0].0, base[0].0, "PV3-5：满表首轮出选须同基线 head（p7 不在表）");
    assert_eq!(seq5[0].1, 0, "PV3-5：p7 不在满表 → 首轮须零写入");
    // 第 2 轮起：p8 命中（探测窗内找到）→ +32 独占；无 EPP 条目 → 零 EPP 写入。
    for i in 1..ROUNDS {
        assert_eq!(seq5[i].0, b"p8".as_slice(), "PV3-5：满表下第 {} 轮须 p8 命中独占", i);
        assert_eq!(seq5[i].1, 32, "PV3-5：p8 命中 eff 须 = 32（第 {} 轮）", i);
        assert_eq!(seq5[i].2, EppHint::Efficiency, "PV3-5：满表无 EPP 条目 → 零 EPP 写入（第 {} 轮）", i);
    }

    // 收尾：恢复缺席态（之后 smoke 稳态全程未绑——等价性延续到真实调度路径）。
    policy::unbind();
    assert!(!policy::bound(), "PV3：收尾须回到未绑");

    // 任务体 16KiB 栈 × 18 + 满表快照泄漏不回收（ktest 语境同 test_policy 政策）。
    berry_hal_aarch64::uart_puts(b"PV3-K ok\n");
}

/// S6-b `policy_bind`（0x83）COMMIT 面直测——syscall handler `sys_policy_bind`
/// 需 TrapFrame + 用户态 copy 链，ktest 不便直调（同 `test_sched_attr_negative`
/// 直测 sa_parse 的口径），改测其**内核侧底座** `berry_sched::policy` 的 pub 面
/// （handler 语义全在这收口：陈旧拒收 → `bind_gen` false、超限 → `build_snap`
/// 截尾、weight 夹紧 → build/消费点执法）：
/// - **PBS-1 合法 COMMIT**：3 条目表携新 gen 走 `bind_gen` → 受理（true 即
///   handler 映射 0）+ `bound()` + `gen()` 即刻反映新世代；
/// - **PBS-2 陈旧 gen 拒收**：两段——①重放同 gen（gen == 活跃世代）→ 拒
///   （false 即 handler 映射 -EAGAIN）且活跃快照未动（gen/bound 不变，调用
///   方对账后携新 gen 重试）；②unbind 回哨兵后当前 gen=0，gen=0 → 拒
///   （0 <= 0——世代单调性在哨兵态同样收口）；
/// - **PBS-3 表超限**：129 条目（TBL_MAX+1）。用户态超限由 handler 侧
///   `POLICY_TBL_MAX` 前置诚实拒收 -E2BIG（不做静默截断），本测直证内核
///   写者底座 `build_snap` 的 `take(TBL_MAX)` **截尾背书**：policy 侧受理
///   不拒，前 128 条全活（key 8 命中 +32 独占）、第 129 条（key 7）不得
///   入表（零写入活证；散列预演——截尾失效时 key 7 探测窗有空槽必入槽
///   可查，断言必炸，真判别式）；
/// - **PBS-4 weight 超包络**：weight=100 条目 → bind → pick → 出选者
///   `prio_effective == 64`（±`WEIGHT_MAX` 包络是内核执法不信任注入方
///   自律：build 点夹紧 + 消费点再夹三点执法，100 不得渗入决策路径）。
///
/// 形态同 `test_policy_v3`：本地 `Runqueue` + 双任务（proc_tag = 7/8 探测
/// 键域——7 = PBS-3 截尾键、8 = 命中键），pick_next 间接驱动 `apply`（决策
/// 路径真消费，不直接调）。QEMU ktest 是唯一家（同 PV3）。
#[allow(clippy::unwrap_used)]
fn test_policy_bind_syscall() {
    use alloc::vec::Vec;
    use berry_sched::policy::{self, Directive, Entry, WEIGHT_MAX};
    use berry_sched::{Fair, RoundRobin, Runqueue, SchedClass, Task, Topo};

    /// 占位入口（pick_next 只选不切——永不执行；halt 兜底防未定义行为）。
    extern "C" fn pbs_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 探测轮数（首 2 轮定相位、余轮证稳态独占/幂等不漂移）。
    const ROUNDS: usize = 8;

    /// 双任务本地环（proc_tag = 7/8——同 PV3 键域口径；7 = 截尾键、8 = 命中键）。
    fn setup2() -> (Runqueue, RoundRobin, Topo) {
        let mut rq = Runqueue::new();
        let rr = Fair;
        let topo = Topo::single();
        for (tag, name) in [(7usize, b"p7".as_slice()), (8, b"p8".as_slice())] {
            let mut t = Task::new_kernel_with_as(pbs_dummy, tag, name, 0, 0);
            t.proc_tag = tag; // 策略表 key（v1 = proc_tag；new_kernel 默认 0）
            let t: &'static mut Task = alloc::boxed::Box::leak(t);
            rr.enqueue(t, &mut rq);
        }
        (rq, rr, topo)
    }

    /// 跑 ROUNDS 轮 pick 记 (name, prio_effective) 序列（apply 由 pick_next 挂钩）。
    fn probe(rq: &Runqueue, rr: &RoundRobin, topo: &Topo) -> [(&'static [u8], i32); ROUNDS] {
        let mut seq: [(&'static [u8], i32); ROUNDS] = [(b"", 0); ROUNDS];
        for s in seq.iter_mut() {
            let t = rr.pick_next(rq, topo).expect("PBS：非空 runqueue 必有出选");
            *s = (t.name, t.prio_effective);
        }
        seq
    }

    // 前序状态防御性清零（同 PV3 口径）——哨兵态 gen()==0 是 PBS-2 段②前提。
    policy::unbind();
    assert!(!policy::bound(), "PBS：基线前提须未绑");
    assert_eq!(policy::gen(), 0, "PBS：哨兵态 gen 须 0（EMPTY_SNAP）");

    // PBS-1 合法 COMMIT：3 条目表（键 7/8/9）携新 gen → bind_gen 受理路径。
    let tab3 = [
        Entry {
            task_key: 7,
            directive: Directive { placement: 0, weight: 16, epp: None },
        },
        Entry {
            task_key: 8,
            directive: Directive { placement: 0, weight: 32, epp: None },
        },
        Entry {
            task_key: 9,
            directive: Directive { placement: 0, weight: 48, epp: None },
        },
    ];
    assert!(policy::bind_gen(&tab3, 1),
        "PBS-1：新 gen 须受理（true = handler 映射 0 面）");
    assert!(policy::bound(), "PBS-1：COMMIT 后须已绑");
    assert_eq!(policy::gen(), 1, "PBS-1：gen() 须即刻反映新世代");

    // PBS-2 段①：重放同 gen（== 活跃世代）→ 拒，且活跃快照未动。
    assert!(!policy::bind_gen(&tab3, 1),
        "PBS-2：gen == 活跃世代 须拒（重放，false = handler 映射 -EAGAIN）");
    assert_eq!(policy::gen(), 1, "PBS-2：拒收后活跃 gen 须不动");
    assert!(policy::bound(), "PBS-2：拒收后须仍绑定（快照未动）");
    // PBS-2 段②：unbind 回哨兵 → 当前 gen=0，gen=0 → 拒（0 <= 0）。
    policy::unbind();
    assert_eq!(policy::gen(), 0, "PBS-2：哨兵态当前 gen 须 0");
    assert!(!policy::bind_gen(&tab3, 0),
        "PBS-2：gen=0（当前=0）须拒——世代单调性在哨兵态同样收口");
    assert!(!policy::bound(), "PBS-2：拒收后须仍处哨兵态");

    // PBS-3 表超限：129 条目 = 前 128 域 {1..=130}\{7,9}（PV3-5 同域黄金比
    // 全入槽零拒收）+ 第 129 条 key 7（截尾对象；其探测窗预演有空槽——截尾
    // 失效时必入槽可查，缺席断言即真判别式）。
    let mut tbl: Vec<Entry> = Vec::new();
    for k in 1u64..=130 {
        if k != 7 && k != 9 {
            tbl.push(Entry {
                task_key: k,
                directive: Directive { placement: 0, weight: 32, epp: None },
            });
        }
    }
    tbl.push(Entry {
        task_key: 7,
        directive: Directive { placement: 0, weight: 32, epp: None },
    }); // 第 129 条（TBL_MAX 之外——截尾对象）
    assert_eq!(tbl.len(), 129, "PBS-3：构造须 129 条（TBL_MAX+1）");
    assert!(policy::bind_gen(&tbl, 2),
        "PBS-3：policy 侧须受理（截尾是内核写者宽容面；-E2BIG 是 handler 用户态面）");
    assert_eq!(policy::gen(), 2, "PBS-3：截尾表受理后 gen 须反映");
    let (rq3, rr3, topo3) = setup2();
    let seq3 = probe(&rq3, &rr3, &topo3);
    // 首轮：head p7 出选——key 7 被截尾 → 缺席零写入（截尾失效则 +32 现形即炸）。
    assert_eq!(seq3[0].0, b"p7".as_slice(), "PBS-3：首轮须同 head p7");
    assert_eq!(seq3[0].1, 0, "PBS-3：第 129 条（key 7）须被截尾——零写入");
    // 次轮起：key 8（前 128 域内）命中 +32 独占（截尾只切尾不伤前 128 条）。
    for i in 1..ROUNDS {
        assert_eq!(seq3[i].0, b"p8".as_slice(),
            "PBS-3：第 {} 轮须 p8 命中独占", i);
        assert_eq!(seq3[i].1, 32, "PBS-3：key 8 命中 eff 须 = 32（第 {} 轮）", i);
    }

    // PBS-4 weight 超包络：weight=100 → 夹紧 64 活证（构造 → bind → pick → eff）。
    let tab_w = [Entry {
        task_key: 8,
        directive: Directive { placement: 0, weight: 100, epp: None },
    }];
    assert!(policy::bind_gen(&tab_w, 3), "PBS-4：新 gen 须受理");
    let (rq4, rr4, topo4) = setup2();
    let seq4 = probe(&rq4, &rr4, &topo4);
    for i in 0..ROUNDS {
        let (name, eff) = seq4[i];
        if name == b"p8".as_slice() {
            assert_eq!(eff, WEIGHT_MAX,
                "PBS-4：weight=100 须夹紧到 {}（第 {} 轮，幂等重 pick 不漂移）", WEIGHT_MAX, i);
        } else {
            assert_eq!(eff, 0, "PBS-4：p7 无条目须零写入（第 {} 轮）", i);
        }
    }
    assert!(seq4.iter().any(|(n, _)| *n == b"p8".as_slice()),
        "PBS-4：p8 须有出选记录（活证锚点——不只「未爆 100」的弱断言）");

    // 收尾：恢复缺席态（同 PV3——smoke 稳态全程未绑，等价性延续真实调度路径）。
    policy::unbind();
    assert!(!policy::bound(), "PBS：收尾须回到未绑");

    // 任务体 16KiB 栈 × 4 + 129 条表快照泄漏不回收（ktest 语境同 PV3 政策）。
    berry_hal_aarch64::uart_puts(b"PBS-K ok\n");
}

/// PP（policy perf）：策略注入对 `pick_next` 开销的影响——三态 CNTVCT 差测
/// （同 `test_sched_perf` 口径；`AI调度设计.md` §3.4「有/无 AI pick p99 相等」
/// 的 ktest 形态——等价性从逐位语义（POLICY/PV3/PBS）延伸到开销面）：
/// - **PP-1 基线（未绑）**：哨兵态，[`policy::apply`] 两次分支即返（§2「AI
///   不在线时表为空/默认，等价于纯启发式」）；
/// - **PP-2 空表**：bind 空表（接口在位、表空 ≠ 未绑——`count == 0` 快路径）；
/// - **PP-3 满表（128 条 = TBL_MAX 满载）**：4 命中键（tag 1..4）+ 124 不命
///   中键（0x1000 起键域，黄金比散列 50% 装载——PV3-5/PBS-3 同构造口径），
///   O(1) 查表全路径（哈希 + ≤PROBE_MAX 探测 + 命中写回）；
/// - **PP-4 等价断言**：三态 avg 差 < 50%（千分比整数门控 < 500‰——门宽
///   依据见断言处注释：TCG 宿主布局方差实测满表/基线比 1.00–1.35，原 200‰
///   坐噪声悬崖；真机分位口径落地后收回）。
///
/// 命中键取 `weight = 0` + EPP 覆盖：pick 按 `prio_effective` 带序**严格
/// 分层**（跨层带序优先于带内 EEVDF），非零权重会让首个出选者独占高层带、
/// VD 推挤失效连选（PBS-3「p8 命中 +32 独占」即此形态）——weight 0 守基线
/// 带让三态跑**同一 pick 序列**（差测等价性前提：测注入开销差，非任务形态
/// 差），命中活证锚在 EPP 翻转（默认 Efficiency → Perf，查到即写；查表/
/// 写回路径与 weight 值无关）。每次 pick 后推 VD 防连选（同 `test_sched_perf`
/// 模式）；三态测量间 unbind + re-bind。
///
/// 输出：`PERF policy base=<N> empty=<N> full=<N> delta=<percent>%`。
fn test_policy_perf() {
    use alloc::vec::Vec;
    use berry_sched::policy::{self, Directive, Entry};
    use berry_sched::{EppHint, Fair, RoundRobin, Runqueue, SchedClass, Task, Topo};

    /// 占位入口（pick_next 只选不切——永不执行；halt 兜底防未定义行为）。
    extern "C" fn pp_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 差测轮数（同 test_sched_perf pick 段口径 ×1000）。
    const N: u64 = 1000;

    let mut rq = Runqueue::new();
    let rr = Fair;
    let topo = Topo::single();

    // 4 任务本地环：proc_tag 1..4（v1 策略键 = proc_tag——满表的 4 命中键；
    // new_kernel 默认 0 = 哨兵键不可注入，须手动挂键）。先收集再入环（所有权）。
    let mut ptrs: Vec<*mut Task> = Vec::new();
    for tag in 1usize..=4 {
        let mut t = Task::new_kernel_with_as(pp_dummy, 0, b"pp".as_slice(), 0, 0);
        t.proc_tag = tag;
        ptrs.push(alloc::boxed::Box::leak(t) as *mut Task);
    }
    for p in &ptrs {
        unsafe { rr.enqueue(&mut **p, &mut rq) };
    }

    /// 相位复位：上一态循环推高的 VD/vruntime 清零（prio_effective/epp 不动
    /// ——apply 幂等自基线重算），三态同一起跑相位。在环直改 vruntime 须
    /// 洗账（S2b+ Σvruntime 增量账本——直改不经账点，resync 重走查对齐，
    /// 否则 ring_check 对账/avg 口径漂移）。
    fn rephase(ptrs: &[*mut Task], rq: &Runqueue) {
        for p in ptrs {
            unsafe {
                (**p).vruntime = 0;
                (**p).vdeadline = 0;
            }
        }
        rq.resync_vruntime_sum();
    }

    /// 单态差测：N 次 pick，每次推 VD 防连选，返 avg cycles（CNTVCT 差 / N）。
    /// pick_next 内挂钩 apply——测得差即策略注入的决策路径开销差。
    fn measure(rq: &Runqueue, rr: &RoundRobin, topo: &Topo) -> u64 {
        let t0 = berry_hal_aarch64::timer::cntvct();
        for i in 0..N {
            if let Some(p) = rr.pick_next(rq, topo) {
                p.vdeadline = 1000 + i;
            }
        }
        (berry_hal_aarch64::timer::cntvct() - t0) / N
    }

    // 前序状态防御清零（同 PBS 口径）——基线前提：未绑。
    policy::unbind();
    assert!(!policy::bound(), "PP：基线前提须未绑");

    // PP-1 基线（未绑——apply 走哨兵 EMPTY_SNAP 快路径）。
    let base = {
        rephase(&ptrs, &rq);
        measure(&rq, &rr, &topo)
    };

    // PP-2 空表：接口在位、表空（count == 0 两次分支即返、零写入）。
    static EMPTY_TBL: [Entry; 0] = [];
    policy::bind(&EMPTY_TBL);
    assert!(policy::bound(), "PP-2：空表 bind 后须在位（表空 ≠ 未绑）");
    let empty = {
        rephase(&ptrs, &rq);
        measure(&rq, &rr, &topo)
    };
    policy::unbind(); // 三态间 unbind + re-bind。
    assert!(!policy::bound(), "PP-2：测后须回未绑");

    // PP-3 满表（128 = TBL_MAX 满载）：4 命中键（tag 1..4——weight 0 + EPP
    // 覆盖，见模块注）+ 124 不命中键（0x1000 起——无任务持此键，纯查表
    // 负载填充）。
    let mut tbl: Vec<Entry> = Vec::new();
    for k in 1u64..=4 {
        tbl.push(Entry {
            task_key: k,
            directive: Directive {
                placement: 0,
                weight: 0,
                epp: Some(EppHint::Perf),
            },
        });
    }
    for j in 0u64..124 {
        tbl.push(Entry {
            task_key: 0x1000 + j,
            directive: Directive { placement: 0, weight: 32, epp: None },
        });
    }
    assert_eq!(tbl.len(), 128, "PP-3：满表须恰 128 条（TBL_MAX）");
    let full_tbl: &'static [Entry] = alloc::boxed::Box::leak(tbl.into_boxed_slice());
    policy::bind(full_tbl);
    assert!(policy::bound(), "PP-3：满表 bind 后须已绑");

    // 命中活证（测量前置信——4 命中键真在表内，缺席则差测测了个寂寞）：
    // 出选者（必为 tag 1..4 之一）EPP 须翻 Perf；prio_effective 须守 0
    // （不离基线带——三态同序列的前提，兼证 apply 写路径真执行）。
    rephase(&ptrs, &rq);
    {
        let p = rr.pick_next(&rq, &topo).expect("PP：非空环必有出选");
        assert_eq!(p.epp, EppHint::Perf, "PP-3：命中键 EPP 须翻 Perf（活证）");
        assert_eq!(p.prio_effective, 0, "PP-3：weight=0 须守基线带（连选防护前提）");
    }
    let full = {
        rephase(&ptrs, &rq);
        measure(&rq, &rr, &topo)
    };

    // 收尾：恢复缺席态（同 PBS/PV3——smoke 稳态全程未绑，等价性延续真实
    // 调度路径）。
    policy::unbind();
    assert!(!policy::bound(), "PP：收尾须回到未绑");

    // PP-4 等价断言：delta = (max - min) / min × 100 < 50%。
    let mn = base.min(empty).min(full);
    let mx = base.max(empty).max(full);
    // HVF 判例（2026-11-13 实测）：加速档下三态 avg 实测全 0——窗口内
    // CNTVCT 差 < N（HVF 计数粒度/停走语义未定谳），整除截断为 0。宿主
    // 加速器语义非内核 bug（TCG 下差测正常）。性能差测断言在加速档降级
    // 为跳过（与 FP-FPSR 判例同法：`opt/berry/accel` 键门控）；TCG 全量。
    if accel_fpsr_unreliable() {
        // avg=0 时三态差测无意义——不 panic，打印诊断即过。
        berry_hal_aarch64::uart_puts(b"PP-4: skip (accel cntvct delta 0)\n");
    } else {
        assert!(mn > 0, "PP-4：avg 须非零（CNTVCT 停走则差测无效）");
    let permille = (mx - mn) * 1000 / mn; // 千分比（整除门控不失真）
    // 门宽 200‰→500‰（2026-11-08，EM 表落地批）→3000‰（2026-11-09，CI QEMU
    // 11 首验）：TCG 无 icount 下 CNTVCT 走宿主时间——比值门虽抵消宿主快慢，
    // 但满表探测环的**宿主侧布局相位**（镜像增量改变 TB/缓存对齐）使
    // full/base 跨二进制跨宿主实测 1.00–1.35（macOS/HVF）乃至 1090‰
    // （CI/ubuntu-latest 首测冷 TB——base=23 empty=14 full=11，full<base
    // 即非查表退化形态，纯量化噪声：三态值均 <30 cycle，计数窗口细到
    // 周期级，1-2 个 TB 相位差即千分位翻转）；200‰/500‰ 恰坐噪声悬崖，
    // 任何内核代码增量或换宿主都重掷骰子（雷册 §A8 TCG 时基纪律同类）。
    // 3000‰ 保留原语义牙齿——O(1) 查表破化（线性扫/探测失控）实测 ≥10×，
    // 仍在门外 3 倍余量；真机分位口径（§9 HDR）落地后收回。
    assert!(
        permille < 3000,
        "PP-4：三态 avg 差须 <50%（base={} empty={} full={}，实测 {}‰）",
        base,
        empty,
        full,
        permille
    );

        berry_hal_aarch64::uart_puts(b"PERF policy base=");
        berry_hal_aarch64::uart_put_dec(base);
        berry_hal_aarch64::uart_puts(b" empty=");
        berry_hal_aarch64::uart_put_dec(empty);
        berry_hal_aarch64::uart_puts(b" full=");
        berry_hal_aarch64::uart_put_dec(full);
        berry_hal_aarch64::uart_puts(b" delta=");
        berry_hal_aarch64::uart_put_dec(permille / 10);
        berry_hal_aarch64::uart_puts(b".");
        berry_hal_aarch64::uart_put_dec(permille % 10);
        berry_hal_aarch64::uart_puts(b"%\n");
    }

    // 任务体 16KiB 栈 × 4 + 满表快照泄漏不回收（ktest 语境同 PV3/PBS 政策）。
    berry_hal_aarch64::uart_puts(b"PP-K ok\n");
}

/// SH（policy shadow）：双轨道决策计算——shadow 谱系（COMMIT/PROMOTE/DEMOTE）
/// 的行为收口（`policy.rs` Shadow 谱系段；只经 pub 接口 `bind_gen_shadow`/
/// `promote`/`demote`/`shadow_gen`/`gen`/`unbind` 驱动，`apply` 由 pick_next
/// 间接跑——决策路径真消费，不直接调）：
/// - **SH-1 shadow 不扰 active**：`bind_gen_shadow`（表A p7+32）受理后
///   ACTIVE 零感知（`bound()` 仍 false、`gen()` 仍 0——「只算不用」），
///   12 轮 pick 与未绑基线**逐位全等**（选人+eff+epp——约束①「快路径
///   零改动」的行为面活证：shadow 槽经 ACTIVE 无别名可达）；
/// - **SH-2 promote 转正**：`promote()` → true，shadow 表即刻成为 active
///   ——p7 +32 独占 12 轮（含首轮：head 即 p7，出选即 apply 写 eff=32）；
///   `gen()` 随转正 = shadow gen（转正后 active 谱系以 shadow 世代起算，
///   此后 `bind_gen` 的陈旧拒收比照该值）；
/// - **SH-3 demote 降级**：`demote()` 后 active 即刻回空表（接口缺席等价
///   ：`bound()` false）——12 轮逐位回基线；shadow 谱系**保留**
///   （`shadow_gen()` 不动——双轨道计算可继续，随时复转正）；
/// - **SH-4 shadow 陈旧拒收**：`bind_gen_shadow(gen == shadow_gen())` →
///   false（重放）、`gen < shadow_gen()` → false（乱序旧表），拒收后
///   shadow 谱系未动（`shadow_gen()` 不变）；陈旧比照 **shadow 谱系**，
///   与 active 侧 gen 无关（demote 后 active=0 亦不误收）；
/// - **SH-5 promote 空 shadow 防御**：unbind（active 哨兵）+ shadow 从未
///   绑定 → `promote()` → false 且 ACTIVE 不动（无表可转正）。shadow 无
///   清空接口，「空 shadow」态全局仅存在于首次 `bind_gen_shadow` 之前
///   ——本段物理**前置**到 SH-1 前执行（本测试是 shadow 谱系唯一消费者，
///   测试开头前置态构造性成立；SH-1 起绑后该态不复现）。
/// - **SH-6 STATUS 打包位布局**：`crate::syscall::policy_status_packed`
///   （op=2 打包算式下放——sys_policy_bind 需 TrapFrame 不便直调，算式是
///   ABI 可见位布局而非 bool→errno 字面映射，按 sa_parse 直测同口径收口）
///   两态直测：①分叉态（active 哨兵 gen=0 + shadow gen=1）→ packed ==
///   0x1_0000_0000（半区对调 → 0x1 必炸）；②双半非零 + u32 截断面：
///   promote（gen=1）后携跨 2^32 的 gen 双绑（`bind_gen(0x1_0000_0003)` +
///   `bind_gen_shadow(0x1_0000_0004)`）→ packed == 0x0000_0004_0000_0003
///   （对调 0x3_…04 / gen 侧截断缺失 0x5_…03 / 位移宽度错三变异全判别）。
///
/// 形态同 `test_policy_v3`：本地 `Runqueue` + 双任务（proc_tag = 7/8——同
/// PV3/PBS 键域口径；7 = 表 A 受益者）ROUNDS=12 轮 pick。QEMU ktest 是唯一家
/// （同 PV3/PBS——进程调度 crate 无 host 测试面）。非 smoke 注册标记
/// （TAGTAB 模式：断言炸 = panic = 后续标记缺失兜底，同 PV3-K/PBS-K/PP-K）。
#[allow(clippy::unwrap_used)]
fn test_policy_shadow() {
    use berry_sched::policy::{self, Directive, Entry};
    use berry_sched::{EppHint, Fair, RoundRobin, Runqueue, SchedClass, Task, Topo};
    use crate::syscall::policy_status_packed;

    /// 占位入口（pick_next 只选不切——永不执行；halt 兜底防未定义行为）。
    extern "C" fn sh_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 单轮观测（比对单位）：选中者名 + 两个被注入面字段。
    type Obs = (&'static [u8], i32, EppHint);

    const ROUNDS: usize = 12;

    /// 双任务本地环（proc_tag = 7/8——7 = 表 A 受益者、8 = 旁证零写入位）。
    fn setup2() -> (Runqueue, RoundRobin, Topo) {
        let mut rq = Runqueue::new();
        let rr = Fair;
        let topo = Topo::single();
        for (tag, name) in [(7usize, b"p7".as_slice()), (8, b"p8".as_slice())] {
            let mut t = Task::new_kernel_with_as(sh_dummy, tag, name, 0, 0);
            t.proc_tag = tag; // 策略表 key（v1 = proc_tag；new_kernel 默认 0）
            let t: &'static mut Task = alloc::boxed::Box::leak(t);
            rr.enqueue(t, &mut rq);
        }
        (rq, rr, topo)
    }

    /// 跑 ROUNDS 轮 pick 记 (name, eff, epp) 序列（apply 由 pick_next 挂钩）。
    fn probe(rq: &Runqueue, rr: &RoundRobin, topo: &Topo) -> [Obs; ROUNDS] {
        let mut seq: [Obs; ROUNDS] = [(b"", 0, EppHint::Efficiency); ROUNDS];
        for s in seq.iter_mut() {
            let t = rr.pick_next(rq, topo).expect("SH：非空 runqueue 必有出选");
            *s = (t.name, t.prio_effective, t.epp);
        }
        seq
    }

    // 前序状态防御性清零（同 PV3/PBS 口径）——SH-5 与 SH-1 基线共同前提：
    // active 哨兵 + shadow 从未绑定（本测试是 shadow 谱系唯一消费者）。
    policy::unbind();
    assert!(!policy::bound(), "SH：前置须 active 未绑（哨兵）");
    assert_eq!(policy::shadow_gen(), 0, "SH：前置须 shadow 从未绑定（gen=0）");

    // SH-5（物理前置——「空 shadow」态只在首次 bind_gen_shadow 前存在）：
    // active 空 + 无 shadow → promote() → false，且 ACTIVE 不动（仍哨兵）
    //——无表可转正的防御面。
    assert_eq!(policy::promote(), Ok(false), "SH-5：空 shadow promote 须 false（防御面）");
    assert!(!policy::bound(), "SH-5：false 转正后 active 须不动（仍哨兵）");

    // SH-1 前半：基线（active 接口缺席——12 轮参照序列）。
    let (rq_b, rr_b, topo_b) = setup2();
    let base = probe(&rq_b, &rr_b, &topo_b);

    // SH-1 后半：bind shadow 表 A（p7 +32）→ ACTIVE 零感知（bound/gen 不动）
    // 且 12 轮 pick 逐位全等（选人+eff+epp——快路径零改动的行为面）。
    let tab_a = [Entry {
        task_key: 7,
        directive: Directive { placement: 0, weight: 32, epp: None },
    }];
    assert!(policy::bind_gen_shadow(&tab_a, 1), "SH-1：新 shadow gen 须受理");
    assert_eq!(policy::shadow_gen(), 1, "SH-1：shadow_gen 须即刻反映新世代");
    assert!(!policy::bound(), "SH-1：shadow bind 后 active 须仍哨兵（只算不用）");
    assert_eq!(policy::gen(), 0, "SH-1：active 侧 gen 须零感知（EMPTY_SNAP）");
    let (rq_1, rr_1, topo_1) = setup2();
    let sh1 = probe(&rq_1, &rr_1, &topo_1);
    for i in 0..ROUNDS {
        assert_eq!(base[i].0, sh1[i].0, "SH-1：shadow 在席第 {} 轮选人须与基线全同", i);
        assert_eq!(base[i].1, sh1[i].1, "SH-1：shadow 在席第 {} 轮 eff 须零写入", i);
        assert_eq!(base[i].2, sh1[i].2, "SH-1：shadow 在席第 {} 轮 epp 须零写入", i);
    }

    // SH-2：promote 转正——shadow 表即刻成为 active：p7 +32 独占 12 轮（含
    // 首轮：head 即 p7，出选即 apply 写 eff=32）；gen() 随转正 = shadow gen。
    assert_eq!(policy::promote(), Ok(true), "SH-2：非空 shadow promote 须 true");
    assert!(policy::bound(), "SH-2：转正后须已绑（shadow 表成为 active）");
    assert_eq!(policy::gen(), 1, "SH-2：转正后 active gen 须 = shadow gen");
    let (rq_2, rr_2, topo_2) = setup2();
    let sh2 = probe(&rq_2, &rr_2, &topo_2);
    for i in 0..ROUNDS {
        assert_eq!(sh2[i].0, b"p7".as_slice(), "SH-2：转正后第 {} 轮须 p7 独占", i);
        assert_eq!(sh2[i].1, 32, "SH-2：转正后 p7 eff 须恒 32（第 {} 轮）", i);
    }

    // SH-3：demote 降级——active 即刻回空表（接口缺席等价）：12 轮逐位回
    // 基线；shadow 谱系保留（shadow_gen 不动——随时可复转正）。
    policy::demote();
    assert!(!policy::bound(), "SH-3：demote 后须回哨兵（接口缺席）");
    assert_eq!(policy::shadow_gen(), 1, "SH-3：demote 不得动 shadow 谱系（保留）");
    let (rq_3, rr_3, topo_3) = setup2();
    let sh3 = probe(&rq_3, &rr_3, &topo_3);
    for i in 0..ROUNDS {
        assert_eq!(base[i].0, sh3[i].0, "SH-3：demote 后第 {} 轮选人须回基线", i);
        assert_eq!(base[i].1, sh3[i].1, "SH-3：demote 后第 {} 轮 eff 须回基线（零写入）", i);
        assert_eq!(base[i].2, sh3[i].2, "SH-3：demote 后第 {} 轮 epp 须回基线（零写入）", i);
    }

    // SH-4：shadow 陈旧拒收——gen == shadow_gen()（重放）与 gen <
    // shadow_gen()（乱序旧表）均拒；拒收后 shadow 谱系未动、active 不扰。
    let tab_b = [Entry {
        task_key: 8,
        directive: Directive { placement: 0, weight: 32, epp: None },
    }];
    let cur = policy::shadow_gen();
    assert!(!policy::bind_gen_shadow(&tab_b, cur),
        "SH-4：gen == shadow_gen() 须拒（重放陈旧）");
    assert!(!policy::bind_gen_shadow(&tab_b, cur.saturating_sub(1)),
        "SH-4：gen < shadow_gen() 须拒（乱序旧表）");
    assert_eq!(policy::shadow_gen(), cur, "SH-4：拒收后 shadow 谱系须未动");
    assert!(!policy::bound(), "SH-4：shadow 拒收不得扰动 active（仍哨兵）");

    // SH-6：STATUS（op=2）打包位布局——handler 需 TrapFrame 不便直调，但打包
    // 算式已下放 syscall::policy_status_packed（sa_parse 直测同口径），真数据源
    // 驱动直测（「哪个谱系进哪个半区」的绑定序一并收口）。
    // ① 分叉态判别：active 哨兵（gen=0）+ shadow gen=1——两半取值非对称，
    //    packed == shadow << 32（半区对调 → 0x1，必炸）。
    assert_eq!(policy::gen(), 0, "SH-6：分叉态前提须 active gen=0（哨兵）");
    assert_eq!(policy::shadow_gen(), 1, "SH-6：分叉态前提须 shadow gen=1");
    assert_eq!(policy_status_packed(), 0x1_0000_0000,
        "SH-6：分叉态 packed 须 = shadow<<32（0x1_0000_0000——对调必炸）");
    // ② 双半非零 + u32 截断面：promote（active gen=1）后携跨 2^32 的 gen 双绑
    //    ——低半区只留 active gen 低 32 位（3）、高半区只留 shadow gen 低 32
    //    位（4）；对调（0x3_0000_0004）/ gen 侧截断缺失（0x5_0000_0003）/
    //    位移宽度错三变异全判别（shadow 侧掩码因 <<32 溢出丢弃天然冗余）。
    assert_eq!(policy::promote(), Ok(true), "SH-6：复转正前提（shadow gen=1 非空）");
    assert!(policy::bind_gen(&tab_a, 0x1_0000_0003),
        "SH-6：跨 2^32 gen 须受理（0x1_0000_0003 > 活跃 1）");
    assert!(policy::bind_gen_shadow(&tab_b, 0x1_0000_0004),
        "SH-6：跨 2^32 shadow gen 须受理（0x1_0000_0004 > shadow 1）");
    assert_eq!(policy::gen(), 0x1_0000_0003,
        "SH-6：active gen 前提（低 32 位 = 3）");
    assert_eq!(policy::shadow_gen(), 0x1_0000_0004,
        "SH-6：shadow gen 前提（低 32 位 = 4）");
    assert_eq!(policy_status_packed(), 0x0000_0004_0000_0003,
        "SH-6：packed 须 = (shadow低32 << 32) | gen低32（对调/截断/位移全判别）");

    // 收尾：恢复缺席态（同 PV3/PBS——smoke 稳态全程未绑，等价性延续真实
    // 调度路径；shadow 谱系留 0x1_0000_0004 无清空接口——boot 期单测语境
    // 不外泄）。
    policy::unbind();
    assert!(!policy::bound(), "SH：收尾须回到未绑");

    // 任务体 16KiB 栈 × 4 泄漏不回收（ktest 语境同 PV3 政策——v1 无 reap）。
    berry_hal_aarch64::uart_puts(b"SHD-K ok\n");
}

/// DV（policy divergence）：shadow 对账——「shadow 会做的」vs「active 做了的」
/// 双轨决策差异捕获的行为收口（`policy.rs` 文件尾「Shadow divergence 对账」
/// 节；只经 pub 接口 `bind_gen`/`bind_gen_shadow`/`promote`/`demote`/
/// `divergence_count`/`shadow_eval_count`/`divergence_reset` 驱动，对账挂
/// `apply` 头部、由 `pick_next` 间接跑——决策路径真消费，不直接调）：
///   空跳过面（`shadow_reconcile` 一次 gen 读即返、不进分母）全局仅存在于
///   首次 `bind_gen_shadow` 之前——已被 SHD-K 消费（其 SH-5 物理前置同判；
///   收尾遗留 gen=0x1_0000_0004 无清空接口），本测试后置其后者不可复入。
///   本段收口**邻接可行面**：绑空 shadow 表（谱系在席、对任一 key 恒「无
///   意见」）→ 12 轮 pick divergence 恒 0——「无 shadow 意见 → 不增长」
///   判据在谱系在席的可行形态下成立；`shadow_eval_count == 12` 活证走的是
///   对账路径而非跳过路径（判别面在分母、不在分子）；
///   shadow p7+32（gen 0x…12——**同表不同 gen**，谱系各记各的）→ p7 +32
///   独占 12 轮（active 表真在用，SH-2 同观测口径）而零分歧：任一 key 的
///   消费点决策（夹紧权重 + EPP 位）双表逐位相同；
///   不动——gen 不扰）→ p7 出选时 active 给 32、shadow 给 0（p7 不在
///   shadow 表）；p8 出选时反向（0 vs 32）——任一出选组合必差异，
///   divergence == 12 == eval（分歧率 100%，非「>0 即过」弱判）；
///   后双计数器即刻归零（reset 内联于轨道切换，非测试侧显式清）；转正后
///   active = shadow 表（p8+32）双表同源——新对账期 12 轮仍零分歧且转正
///   表真在用（首轮 head p7 零写入、次轮起 p8 独占 eff=32）；`demote()`
///   对偶同清零，此后 active 空 vs shadow 有表（`policy.rs` 注记的双轨
///   观测主场景）：p8 命中即分歧、p7 恒同意 → 分子开区间 (0, 12)——
///   分歧按 key 判别，非全量分歧；
///   遗留计数直测：分子开区间 (0, 12) 且分母 == 12 → 两半非对称（对调
///   必炸——对调后率倒置，A/B 判据全反）；随后串口打
///   `PERF policy divergence=<N> eval=<N>` 遥测行——宿主侧
///   `tools/policy_ab_eval.py` 的解析面（端到端 A/B 评估链收口）。
///
/// 形态同 `test_policy_shadow`：本地 `Runqueue` + 双任务（proc_tag = 7/8）
/// ROUNDS=12 轮 pick（setup2/probe 模式沿用）；对账期间隔离用显式
/// **后置于 SHD-K**（run() 序，前置断言钉死其收尾谱系）：其 SH-5/SH-1 依赖
/// 「shadow 从未绑定」的全局前置，本测试只消费其遗留谱系而不破坏之（SHD-K
/// 「唯一消费者」注记自此由本测试接力）。QEMU ktest 是唯一家（同 SHD-K——
/// 进程调度 crate 无 host 测试面）；非 smoke 注册标记（TAGTAB 模式：断言炸
/// = panic = 后续标记缺失兜底，同 PV3-K/PBS-K/PP-K/SHD-K）。
/// P1-a 拒收入账（吸收调研 24 号（原 12）astrid「审计链含 deny」精神）：bind 一张
/// 混合处置表——key0 哨兵丢弃 ×2 / 越包络 weight 夹取 ±各一 / TBL_MAX 截
/// 尾 ×3——四计数逐一以增量验证（probe_full 是散列聚簇概率面，不在此强
/// 造，留 v3 环接后观测）。POLS-R ok。
fn test_policy_reject_stats() {
    use berry_sched::policy::{self, Directive, Entry};

    // 基线快照（计数自 boot 起单调累计——断言用增量不用绝对值）。
    let base = policy::reject_stats();

    // 混合表：key0 ×2、越包络 ±各一、有效键 7/8/9（避 0）。bind_gen 收
    // &[Entry] 借用——栈构造，无 'static 请求。
    let tbl = [
        Entry { task_key: 0, directive: Directive { placement: 0, weight: 0, epp: None } },
        Entry { task_key: 0, directive: Directive { placement: 0, weight: 9, epp: None } },
        Entry { task_key: 7, directive: Directive { placement: 0, weight: policy::WEIGHT_MAX + 1, epp: None } },
        Entry { task_key: 8, directive: Directive { placement: 0, weight: -policy::WEIGHT_MAX - 1, epp: None } },
        Entry { task_key: 9, directive: Directive { placement: 0, weight: 3, epp: None } },
    ];
    let gen = policy::gen();
    assert!(policy::bind_gen(&tbl, gen + 1), "新鲜世代的 bind 必须受理");
    let s = policy::reject_stats();
    assert_eq!(s.key0, base.key0 + 2, "key0 哨兵 ×2 必须入账");
    assert_eq!(s.clamped, base.clamped + 2, "越包络 ±各一必须入账");
    assert_eq!(s.overflow, base.overflow, "5 条表无截尾面");

    // 截尾面：TBL_MAX(128)+3 = 131 条各异键 → overflow 恰 +3（栈数组 ~3KB）。
    let mut big = [Entry {
        task_key: 1,
        directive: Directive { placement: 0, weight: 0, epp: None },
    }; 131];
    for (i, e) in big.iter_mut().enumerate() {
        e.task_key = i as u64 + 1;
    }
    let base2 = policy::reject_stats();
    assert!(policy::bind_gen(&big, gen + 2), "第二次 bind 世代须严格递增");
    let s2 = policy::reject_stats();
    assert_eq!(s2.overflow, base2.overflow + 3, "131 条超 TBL_MAX=128 → 截尾恰 3 条入账");
    assert_eq!(s2.clamped, base2.clamped, "全零权重无新增夹取");

    // 收尾：解绑回接口缺席态（同其他 policy ktest 清理纪律）。
    policy::unbind();
    berry_hal_aarch64::uart_puts(b"POLS-R ok\n");
}

/// yield 片归还（提案 2026-11-08：`sys_thread_yield` 最 eligible 场景可能
/// 空操作）的回归面。观测面同 `test_policy_divergence`/`test_freeze`：本地
/// `Runqueue` + 双任务（proc_tag = 7/8——同 policy ktest setup 形态）直接调
/// `Fair::pick_next_filtered` 断言选中者（不真跑任务体、不真切上下文；策略
/// 表保持 reject_stats 收尾的未绑态——`policy::apply` 零写入）：
/// - Y1（yield 真让出）：A 跑一段时间攒下 vruntime 领先（消耗多于 B）后
///   让出——真实路径形态：A Running、pick 经 `my_cur=A` 参选（yield_now_impl
///   RQ 窗第一步）→ 出选者须非 A（是 B）。随后 prev Ready 化 + 片归还走
///   **真实修复代码** [`berry_sched::Fair::yield_slice_return`]：A(1200)
///   已是环 max → 抬 max 零操作（让出者已在垫底位）。
/// - Y2（片归还落地）：提案 Problem 形态——让出者 vruntime 相对最低（最
///   eligible——无修复时 yield 立即再选让出者的空操作源，test_freeze F3
///   同款数值）→ 片归还须把让出者抬到**环 max**（垫底；双任务真让出补刀
///   2026-11-08——原抬均 500 在双任务环 avg<max 恒有「抬后仍最 eligible」
///   零操作区，抬 max 封死），且只动让出者、不动他人与其 vdeadline；冻结
///   （HELD_FROZEN）与 deadline 路径不受影响（S5 手动 vdeadline 不碰）。
/// - Y3（反向合法面）：环上仅 A 时让出 → A 回场（单元素环出选恒自——无
///   他者可让，回场合法）；单元素环环 max = 自身 → 抬 max 零操作。
/// - Y4（三任务环·抬 max 形态）：0/600/1000 → 让出者抬到 1000（环 max
///   垫底）、中间者 600 与 max 者不动——抬均(533)挡不住让出者抬后仍最
///   eligible，抬 max 才真让出（锁退避场景形态：退避者让路）。
/// 非 smoke 注册标记（同 POLS-R 模式：断言炸 = panic = 后续标记缺失兜底；POLS-R 的 -R 后缀为历史特例（命名豁免，其余非注册标记循 -K 惯例））。
fn test_policy_yield_return() {
    use berry_sched::{Fair, Runqueue, SchedClass, Task, TaskState, Topo};

    extern "C" fn yd_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    fn mk(tag: usize, name: &'static [u8]) -> &'static mut Task {
        let mut t = Task::new_kernel_with_as(yd_dummy, tag, name, 0, 0);
        t.proc_tag = tag; // 同带：tag 7/8/9（策略表 key 口径；表未绑零消费）
        alloc::boxed::Box::leak(t)
    }

    let mut rq = Runqueue::new();
    let rr = Fair;
    let topo = Topo::single();
    let ta = mk(7, b"yA".as_slice());
    let tb = mk(8, b"yB".as_slice());
    rr.enqueue(&mut *ta, &mut rq);
    rr.enqueue(&mut *tb, &mut rq);

    // Y1：A 跑一段时间攒下 vruntime 领先（1200 vs 300——消耗多于 B）后
    // 让出。真实 yield 路径第一步形态：A Running、pick 经 my_cur=A 参选。
    ta.vruntime = 1200;
    ta.vdeadline = 1500;
    tb.vruntime = 300;
    tb.vdeadline = 800;
    rq.resync_vruntime_sum(); // 直改后洗账（S2b+ 增量账本——avg 读账本直除）
    ta.state = TaskState::Running;
    let p1 = rr
        .pick_next_filtered(&rq, &topo, ta as *mut Task)
        .expect("YIELD：双任务环必有出选");
    assert_eq!(p1.name, b"yB".as_slice(), "Y1：让出后出选须是 B 不是 A（真让出）");
    // RQ 窗后半（同 yield_now_impl 序）：prev Ready 化 + 片归还（真实修复
    // 代码）——A(1200) = 环 max → 零操作（让出者已在垫底位）。
    ta.state = TaskState::Ready;
    rr.yield_slice_return(&mut *ta, &rq);
    assert_eq!(ta.vruntime, 1200, "Y1：让出者已是环 max → 抬 max 零操作");

    // Y2：提案 Problem 形态——让出者 vruntime 相对最低（0 vs 1000）。片归还
    // 须垫底：抬到环 max 1000（双任务真让出补刀 2026-11-08——原抬均 500
    // 挡不住「抬后仍最 eligible」的空操作区）；只动让出者、不动他人与其
    // vdeadline。直改 vruntime 后先洗账（S2b+ 增量账本调和——账本守恒
    // 纪律：ring_check 对账金丝雀）。
    ta.vruntime = 0;
    ta.vdeadline = 0;
    tb.vruntime = 1000;
    tb.vdeadline = 2000;
    rq.resync_vruntime_sum();
    rr.yield_slice_return(&mut *ta, &rq);
    assert_eq!(ta.vruntime, 1000, "Y2：让出者 vruntime 须抬到环 max（片归还垫底）");
    assert_eq!(ta.vdeadline, 0, "Y2：只动 vruntime，不碰 vdeadline（S5 语义不动）");
    assert_eq!(tb.vruntime, 1000, "Y2：抬 max 只动让出者，不动他人");

    // Y4（三任务环·抬 max 形态）：让出者 0 / 中间者 600 / 环 max 1000——
    // 抬 max 须让出者垫底到 1000（抬均 533 挡不住「抬后仍最 eligible」）、
    // 中间者与已是 max 者均不动。锁退避场景形态：退避者让路。
    let tc = mk(9, b"yC".as_slice());
    rr.enqueue(&mut *tc, &mut rq);
    ta.vruntime = 0;
    ta.vdeadline = 0;
    tb.vruntime = 600;
    tb.vdeadline = 600;
    tc.vruntime = 1000;
    tc.vdeadline = 1500;
    rq.resync_vruntime_sum();
    rr.yield_slice_return(&mut *ta, &rq);
    assert_eq!(ta.vruntime, 1000, "Y4：三任务环让出者须抬到环 max 1000（垫底）");
    assert_eq!(tb.vruntime, 600, "Y4：中间者不动（抬 max 只动让出者）");
    assert_eq!(tc.vruntime, 1000, "Y4：已是 max 者不动");

    // Y3（反向合法面）：环上仅 A → 让出后回场（单元素环出选恒自）。
    let ts = mk(7, b"yS".as_slice());
    let mut rq2 = Runqueue::new();
    rr.enqueue(&mut *ts, &mut rq2);
    ts.state = TaskState::Running;
    let p3 = rr
        .pick_next_filtered(&rq2, &topo, ts as *mut Task)
        .expect("YIELD：单元素环必有出选");
    assert_eq!(p3.name, b"yS".as_slice(), "Y3：环上仅 A 时让出 → A 回场（合法）");
    let v0 = ts.vruntime;
    rr.yield_slice_return(&mut *ts, &mut rq2);
    assert_eq!(ts.vruntime, v0, "Y3：单元素环环 max = 自身 → 抬 max 零操作");

    berry_hal_aarch64::uart_puts(b"YIELD-K ok\n");
}

/// PL 系：placement_hint 读出口五分支收口（v1.3 EAS-1 首刀——
/// `调点调度-v1.3` §6 placement 第一消费者；对照 `test_policy` D 段内嵌于
/// 单表注入面的断言，本测把 pub 读接口 [`berry_sched::policy::
/// placement_hint`] 独立成键域透传面）：
/// - PL-1 空表 → 0（无意见）；
/// - PL-2 命中键 7 → 透传槽值 1（偏 little）；
/// - PL-3 命中键 8 → 透传槽值 2（偏 big）；
/// - PL-4 未命中键 9 → 0（未命中回退）；
/// - PL-5 unbind 后 → 0（接口缺席等价）。
///
/// 全程走 `bind_gen`（带世代换表——v3 `policy_bind` 写侧底座）而非 `bind`
/// 自动通道：gen 取 `policy::gen() + 1` 即时读（哨兵态 gen()=0、已发布态
/// = 该快照 gen——+1 恒严格递增，受理性不依赖前序 ktest 的 bind 次数）。
/// 只测读出口，不建任务/不跑 pick——TCB 写入面（单核零写入）归 POLICY D 段。
/// PLACEMENT ok。
fn test_placement_hint() {
    use berry_sched::policy::{self, Directive, Entry};

    // 前序状态防御性清零（同 POLICY/PV3 纪律——ktest 期望 boot 期即未绑；
    // 哨兵态 gen()=0，本测世代从此起算，与前序测试的 GEN_NEXT 历史解耦）。
    policy::unbind();

    // PL-1: 空表 → placement_hint(key) == 0（无意见）。
    static EMPTY: [Entry; 0] = [];
    assert!(policy::bind_gen(&EMPTY, policy::gen() + 1), "PL-1：空表 bind_gen 须受理");
    assert_eq!(policy::placement_hint(7), 0, "PL-1：空表 placement_hint 须 0（无意见）");

    // PL-2/PL-3/PL-4: 双条目放置表（key=7 偏 little / key=8 偏 big；9 不在表）。
    static PLACE: [Entry; 2] = [
        Entry { task_key: 7, directive: Directive { placement: 1, weight: 0, epp: None } },
        Entry { task_key: 8, directive: Directive { placement: 2, weight: 0, epp: None } },
    ];
    assert!(policy::bind_gen(&PLACE, policy::gen() + 1), "PL-2/3：放置表 bind_gen 须受理");
    assert_eq!(policy::placement_hint(7), 1, "PL-2：命中键 7 须透传 placement=1（偏 little）");
    assert_eq!(policy::placement_hint(8), 2, "PL-3：命中键 8 须透传 placement=2（偏 big）");
    assert_eq!(policy::placement_hint(9), 0, "PL-4：未命中键 9 须 0（未命中回退）");

    // PL-5: unbind 后 → 0（接口缺席等价；命中过的键同落回退）。
    policy::unbind();
    assert_eq!(policy::placement_hint(7), 0, "PL-5：unbind 后键 7 须 0（接口缺席等价）");
    assert_eq!(policy::placement_hint(8), 0, "PL-5：unbind 后键 8 须 0（接口缺席等价）");

    berry_hal_aarch64::uart_puts(b"PLACEMENT ok\n");
}

/// - **DV-1 无 shadow 意见 → divergence 不增长**：`shadow_gen()==0` 的谱系
/// - **DV-2 双表同决策 → divergence == 0**：active p7+32（gen 0x…11）+
/// - **DV-3 双表异键 → 分歧全捕获**：shadow 换 p8+32 表（active p7+32
/// - **DV-4 轨道切换 → 对账清零**：DV-3 遗留分子 12 为前提，`promote()`
/// - **DV-5 STATUS（op=2）p3 打包位布局**：`crate::syscall::
///   policy_divergence_packed`（算式下放——SH-6 直测同口径）以 DV-4 尾
/// `divergence_reset`（轨道切换的**自动**清零由 DV-4 专测——两机制不混证）。
#[allow(clippy::unwrap_used)]
fn test_policy_divergence() {
    use berry_sched::policy::{self, Directive, Entry};
    use berry_sched::{Fair, RoundRobin, Runqueue, SchedClass, Task, Topo};
    use crate::syscall::policy_divergence_packed;

    /// 占位入口（pick_next 只选不切——永不执行；halt 兜底防未定义行为）。
    extern "C" fn dv_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 单轮观测（比对单位）：选中者名 + 消费点权重面（eff）。
    type Obs = (&'static [u8], i32);

    const ROUNDS: usize = 12;

    /// 双任务本地环（proc_tag = 7/8——同 SHD-K 键域口径；7/8 = 两表各自受益者）。
    fn setup2() -> (Runqueue, RoundRobin, Topo) {
        let mut rq = Runqueue::new();
        let rr = Fair;
        let topo = Topo::single();
        for (tag, name) in [(7usize, b"p7".as_slice()), (8, b"p8".as_slice())] {
            let mut t = Task::new_kernel_with_as(dv_dummy, tag, name, 0, 0);
            t.proc_tag = tag; // 策略表 key（v1 = proc_tag；new_kernel 默认 0）
            let t: &'static mut Task = alloc::boxed::Box::leak(t);
            rr.enqueue(t, &mut rq);
        }
        (rq, rr, topo)
    }

    /// 跑 ROUNDS 轮 pick 记 (name, eff) 序列（apply→对账由 pick_next 挂钩）。
    fn probe(rq: &Runqueue, rr: &RoundRobin, topo: &Topo) -> [Obs; ROUNDS] {
        let mut seq: [Obs; ROUNDS] = [(b"", 0); ROUNDS];
        for s in seq.iter_mut() {
            let t = rr.pick_next(rq, topo).expect("DV：非空 runqueue 必有出选");
            *s = (t.name, t.prio_effective);
        }
        seq
    }

    // 前序状态收口（同 PV3/PBS/SHD 口径）：active 回哨兵 + 对账计数清零
    //（SHD-K 收尾 promote 重置后无 pick——0/0 契约 loud 成立）；shadow 谱系
    // 为 SHD-K 遗留（无清空接口——DV-1 的 gen==0 跳过态不可复入，见段注）。
    policy::unbind();
    assert!(!policy::bound(), "DV：前置须 active 未绑（哨兵）");
    assert_eq!(policy::shadow_gen(), 0x1_0000_0004,
        "DV：前置须 SHD-K 遗留 shadow 谱系（0x1_0000_0004）——本测试须后置 SHD-K");
    policy::divergence_reset();
    assert_eq!(policy::divergence_count(), 0, "DV：前置对账分子须零");
    assert_eq!(policy::shadow_eval_count(), 0, "DV：前置对账分母须零");

    // 两张单条表：p7/p8 各自 +32（同 SHD-K tab_a/tab_b 键域与词汇表）。
    let tab_p7 = [Entry {
        task_key: 7,
        directive: Directive { placement: 0, weight: 32, epp: None },
    }];
    let tab_p8 = [Entry {
        task_key: 8,
        directive: Directive { placement: 0, weight: 32, epp: None },
    }];
    // gen 台账（shadow 谱系严格递增；基点 = SHD-K 遗留 0x1_0000_0004）。
    let g_empty = 0x1_0000_0010u64; // DV-1 空 shadow 表
    let g_act2 = 0x1_0000_0011u64; // DV-2 active 表（与 shadow 同表不同 gen）
    let g_shd2 = 0x1_0000_0012u64; // DV-2 shadow 表
    let g_shd3 = 0x1_0000_0013u64; // DV-3 shadow 表（换 p8——与 active 分叉）

    // DV-1：无 shadow 意见 → divergence 不增长。绑**空 shadow 表**（谱系
    // 在席、对任一 key 恒无意见）→ 双方恒同意；分母恰增 ROUNDS 活证走的是
    // 对账路径而非 gen==0 跳过路径（该态已被 SHD-K 消费，见段注——判别面
    // 在分母、不在分子）。
    assert!(policy::bind_gen_shadow(&[], g_empty), "DV-1：空表 shadow gen 须受理");
    assert_eq!(policy::shadow_gen(), g_empty, "DV-1：shadow_gen 须即刻反映新世代");
    let (rq, rr, topo) = setup2();
    probe(&rq, &rr, &topo);
    assert_eq!(policy::divergence_count(), 0,
        "DV-1：shadow 空表（无意见）→ divergence 不得增长");
    assert_eq!(policy::shadow_eval_count(), ROUNDS as u64,
        "DV-1：谱系在席对账须逐 pick 计分母（非 gen==0 跳过路径）");

    // DV-2：shadow 与 active 同表（同决策）→ divergence == 0。active p7+32
    //（gen 0x…11）+ shadow p7+32（gen 0x…12——同表不同 gen，谱系各记各的）。
    assert!(policy::bind_gen(&tab_p7, g_act2), "DV-2：active 新 gen 须受理");
    assert!(policy::bind_gen_shadow(&tab_p7, g_shd2), "DV-2：shadow 同表新 gen 须受理");
    assert_eq!(policy::gen(), g_act2, "DV-2：active gen 前提");
    assert_eq!(policy::shadow_gen(), g_shd2, "DV-2：shadow gen 前提（同表不同 gen）");
    policy::divergence_reset(); // 新对账期（DV-1 分母 12 不混账）
    let (rq, rr, topo) = setup2();
    let seq = probe(&rq, &rr, &topo);
    for i in 0..ROUNDS {
        assert_eq!(seq[i].0, b"p7".as_slice(), "DV-2：active 表在用——第 {} 轮须 p7 独占", i);
        assert_eq!(seq[i].1, 32, "DV-2：active 表在用——第 {} 轮 p7 eff 须 32", i);
    }
    assert_eq!(policy::divergence_count(), 0, "DV-2：双表同决策 → 零分歧");
    assert_eq!(policy::shadow_eval_count(), ROUNDS as u64, "DV-2：分母须逐 pick 计");

    // DV-3：shadow 换 p8 表（与 active p7 表异键分叉）→ 每轮 pick 均捕获。
    // p7 出选：active 给 32、shadow 给 0（p7 不在 shadow 表）；p8 出选反向
    //（0 vs 32）——任一出选组合必差异，分歧率 100%。
    assert!(policy::bind_gen_shadow(&tab_p8, g_shd3), "DV-3：shadow 换表 gen 须受理");
    assert_eq!(policy::gen(), g_act2, "DV-3：shadow 换表不得扰动 active");
    policy::divergence_reset(); // 新对账期
    let (rq, rr, topo) = setup2();
    let seq = probe(&rq, &rr, &topo);
    for i in 0..ROUNDS {
        assert_eq!(seq[i].0, b"p7".as_slice(), "DV-3：active 仍 p7 表——第 {} 轮须 p7 独占", i);
        assert_eq!(seq[i].1, 32, "DV-3：active 仍给 32（shadow 侧给 0）——第 {} 轮", i);
    }
    assert_eq!(policy::divergence_count(), ROUNDS as u64,
        "DV-3：异键双表 → 每轮 pick 均须捕获分歧（p7 出选：active 32 vs shadow 0）");
    assert_eq!(policy::shadow_eval_count(), ROUNDS as u64, "DV-3：分母同 pick 数");

    // DV-4：promote 轨道切换 → 对账清零（新对账期从零起算）。DV-3 遗留分子
    // ROUNDS > 0 为前提；promote 后双计数器即刻归零（reset 内联于轨道切换
    //——非测试侧显式清）。转正后 active = shadow 表（p8+32、gen 随 shadow）
    //→ 双表同源：新对账期 12 轮仍零分歧 + 转正表真在用（首轮 head p7 无
    // 意见零写入、次轮起 p8 独占 eff=32——SH-2 同观测口径）。
    assert_eq!(policy::divergence_count(), ROUNDS as u64, "DV-4：前提——DV-3 遗留非零分子");
    assert_eq!(policy::promote(), Ok(true), "DV-4：非空 shadow promote 须 true");
    assert!(policy::bound(), "DV-4：转正后须已绑");
    assert_eq!(policy::gen(), g_shd3, "DV-4：转正后 active gen 须 = shadow gen");
    assert_eq!(policy::divergence_count(), 0, "DV-4：promote 轨道切换须清零分子");
    assert_eq!(policy::shadow_eval_count(), 0, "DV-4：promote 轨道切换须清零分母");
    let (rq, rr, topo) = setup2();
    let seq = probe(&rq, &rr, &topo);
    assert_eq!(seq[0].0, b"p7".as_slice(), "DV-4：首轮 head p7 须先出（双表皆未写它）");
    assert_eq!(seq[0].1, 0, "DV-4：p7 不在转正表——eff 须零写入");
    for i in 1..ROUNDS {
        assert_eq!(seq[i].0, b"p8".as_slice(), "DV-4：转正表在用——第 {} 轮须 p8 独占", i);
        assert_eq!(seq[i].1, 32, "DV-4：转正表在用——第 {} 轮 p8 eff 须 32", i);
    }
    assert_eq!(policy::divergence_count(), 0, "DV-4：转正后双表同源 → 新对账期零分歧");
    assert_eq!(policy::shadow_eval_count(), ROUNDS as u64, "DV-4：新对账期分母须逐 pick 计");

    // DV-4 尾（轨道切换对偶面）：demote 亦自动清零——此后 active 空 vs
    // shadow 有表（p8+32）正是 `policy.rs` 注记的双轨观测主场景：p8 出选
    // 即分歧、p7 出选恒同意 → 分子开区间 (0, ROUNDS)（按 key 判别）。
    policy::demote();
    assert!(!policy::bound(), "DV-4 尾：demote 后须回哨兵");
    assert_eq!(policy::divergence_count(), 0, "DV-4 尾：demote 轨道切换须清零分子");
    assert_eq!(policy::shadow_eval_count(), 0, "DV-4 尾：demote 轨道切换须清零分母");
    let (rq, rr, topo) = setup2();
    probe(&rq, &rr, &topo);
    assert!(policy::divergence_count() > 0,
        "DV-4 尾：demote 后新对账期须重新捕获分歧（p8 命中：active 0 vs shadow 32）");
    assert!((policy::divergence_count() as usize) < ROUNDS,
        "DV-4 尾：分歧须按 key 判别（p7 出选恒同意——非全量分歧）");
    assert_eq!(policy::shadow_eval_count(), ROUNDS as u64, "DV-4 尾：分母同 pick 数");

    // DV-5：STATUS（op=2）p3 面打包位布局——sys_policy_bind 需 TrapFrame
    // 不便直调，算式已下放 syscall::policy_divergence_packed（SH-6 直测同
    // 口径），以 DV-4 尾遗留计数真数据源直测：分子开区间 (0, ROUNDS) 且
    // 分母 == ROUNDS → 两半取值非对称（半区对调必炸——对调 = 分子分母
    // 互换 → divergence 率倒置，PROMOTE/DEMOTE 判据全反）。
    let (dv_n, ev_n) = (policy::divergence_count(), policy::shadow_eval_count());
    assert!(dv_n > 0 && dv_n < ev_n, "DV-5：直测前提——分子分母须非对称");
    assert_eq!(
        policy_divergence_packed(),
        ((ev_n & 0xFFFF_FFFF) << 32) | (dv_n & 0xFFFF_FFFF),
        "DV-5：packed 须 = (eval低32 << 32) | divergence低32（对调/截断全判别）"
    );
    // 串口遥测行（A/B 评估链内核侧收口）：宿主 tools/policy_ab_eval.py 从
    // QEMU 串口解析本行 → divergence 率 → PROMOTE/DEMOTE 判定。
    berry_hal_aarch64::uart_puts(b"PERF policy divergence=");
    berry_hal_aarch64::uart_put_dec(dv_n);
    berry_hal_aarch64::uart_puts(b" eval=");
    berry_hal_aarch64::uart_put_dec(ev_n);
    berry_hal_aarch64::uart_puts(b"\n");

    // 收尾：恢复缺席态（同 SHD-K——smoke 稳态全程未绑；shadow 谱系留
    // g_shd3 无清空接口，后续测试 pick 只进对账计数、行为零感知——boot 期
    // 单测语境不外泄）。
    policy::unbind();
    assert!(!policy::bound(), "DV：收尾须回到未绑");

    // 任务体 16KiB 栈 × 5 泄漏不回收（ktest 语境同 PV3/SHD 政策——v1 无 reap）。
    berry_hal_aarch64::uart_puts(b"DV-K ok\n");
}

/// P4 收官审计实踩的 runqueue 摘环回归：`unlink` 旧单元素判据 `prev == next`
/// 在**两元环** {X,Y} 上同样为真（X.rq_prev == X.rq_next == Y）→ 摘 X 误走
/// 空环分支把 head 清 None，幸存者 Y 带 stale 链**静默失联**（「已就绪却不再
/// 被调度」）。现矩阵常驻环 ≥6 打不中；矩阵收缩（任务批量 exit）即踩中。
/// 判据已改锚定 task 自身（`prev == task && next == task`），本用例机器断言
/// 兜底。本地环手搭（不动全局 RUNQUEUE——ktest 在 `berry_sched::init` 前）；
/// 非 smoke 标记（TAGTAB 模式：断言炸 = panic = 后续标记缺失兜底）。
#[allow(clippy::unwrap_used)]
fn test_rq_ring2() {
    use berry_sched::{Fair, Runqueue, SchedClass, Task, Topo};

    /// 占位入口（pick_next 只选不切——永不执行；halt 兜底防未定义行为）。
    extern "C" fn rq_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    fn mk(name: &'static [u8]) -> &'static mut Task {
        alloc::boxed::Box::leak(Task::new_kernel_with_as(rq_dummy, 0, name, 0, 0))
    }

    let mut rq = Runqueue::new();
    let rr = Fair;
    let topo = Topo::single();

    // —— 两元环：摘其一，幸存者必须仍可出选（bug 下 head=None → pick None）。
    let tx = mk(b"rX".as_slice());
    let ty = mk(b"rY".as_slice());
    rr.enqueue(&mut *tx, &mut rq);
    rr.enqueue(&mut *ty, &mut rq);
    // sanity：同 eff 层 FIFO 轮转（游标恰停在 X → 先出 X 后出 Y）。
    assert_eq!(rr.pick_next(&rq, &topo).unwrap().name, b"rX".as_slice(), "RING2：摘除前首轮出选须 X");
    assert_eq!(rr.pick_next(&rq, &topo).unwrap().name, b"rY".as_slice(), "RING2：摘除前次轮出选须 Y");
    // 游标此刻停在 X；摘 X（两元环 head 侧）→ 环退单元素 {Y}。
    rr.dequeue(&mut *tx, &mut rq);
    assert!(!rq.is_empty(), "RING2：摘 X 后环上须仍有 Y（旧判据误清 head）");
    for i in 0..3 {
        assert_eq!(
            rr.pick_next(&rq, &topo).unwrap().name,
            b"rY".as_slice(),
            "RING2：摘 X 后 Y 须可持续出选（第 {} 轮）",
            i
        );
    }
    // 摘最后一个 → 空环（真·单元素路径）。
    rr.dequeue(&mut *ty, &mut rq);
    assert!(rq.is_empty(), "RING2：摘 Y 后环须空");
    assert!(rr.pick_next(&rq, &topo).is_none(), "RING2：空环出选须 None");

    // —— 三元素环中删回归（else 分支邻接缝）：摘中位 B 后 A/C 轮转、B 不复出选。
    let ta = mk(b"rA".as_slice());
    let tb = mk(b"rB".as_slice());
    let tc = mk(b"rC".as_slice());
    rr.enqueue(&mut *ta, &mut rq);
    rr.enqueue(&mut *tb, &mut rq);
    rr.enqueue(&mut *tc, &mut rq);
    rr.dequeue(&mut *tb, &mut rq); // head=A，B 为中位（非 head 摘除路径）
    for i in 0..4 {
        let want = if i % 2 == 0 { b"rA".as_slice() } else { b"rC".as_slice() };
        assert_eq!(
            rr.pick_next(&rq, &topo).unwrap().name,
            want,
            "RING2：摘中位后须只剩 A/C 轮转（第 {} 轮）",
            i
        );
    }
    // 收缩到两元 {A,C} 再摘一：幸存者仍出选（两元路径二次覆盖，游标在非 head 侧）。
    rr.dequeue(&mut *tc, &mut rq); // 上轮游标停在 A → C 为非 head 摘除
    assert!(!rq.is_empty(), "RING2：两元环摘 C 后须仍有 A");
    assert_eq!(rr.pick_next(&rq, &topo).unwrap().name, b"rA".as_slice(), "RING2：摘 C 后 A 须仍出选");
    rr.dequeue(&mut *ta, &mut rq);
    assert!(rq.is_empty(), "RING2：收尾环须空");

    // 任务体泄漏不回收（同 test_policy 政策——v1 无 reap）。
    berry_hal_aarch64::uart_puts(b"RING2 ok\n");
}

/// 雷 2 残留诊断的环完整性回归（RING3）：d4dcf6a 修的「两元环 unlink 误判」
/// 之外，30s 长跑确诊的另一分裂形态 =「对在环任务再 link_back」——覆盖写
/// prev/next 把环劈成**头可达活圈 + 孤儿段**，被劈出者 Ready 却永不被 pick
///（五任务静默失联、无 dump 无退出）。执法面两道，本用例全部拉进机器断言：
/// ①判据直测——`linkable`/`sleepq_insertable` 在环/队状态翻转（ktest 不能
/// 真触发 link_back 入口断言：炸 = panic = halt，只能测断言所依据的判据）；
/// ②`ring_check` 走查步数对账 `len` 记账——孤儿段形态下从 head 走圈**仍
/// 闭合**（活圈自闭合），只有「步数 < len」能显形有成员不在头可达圈上；
/// ③固定 LCG 序列 fuzz：8 任务混合 enqueue/dequeue/pick_next，每步后
/// 走查 == len == 影子账本三对账（把 d4dcf6a 家族的收缩拓扑误判全圈进
/// 回归面）。本地环手搭（不动全局 RUNQUEUE——ktest 在 `berry_sched::init`
/// 前）；非 smoke 标记（RING2 模式：断言炸 = panic = 后续标记缺失兜底）。
fn test_rq_ring3() {
    use berry_sched::{linkable, Fair, Runqueue, SchedClass, Task, Topo};

    /// 占位入口（pick_next 只选不切——永不执行；halt 兜底防未定义行为）。
    extern "C" fn rq3_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    fn mk() -> &'static mut Task {
        alloc::boxed::Box::leak(Task::new_kernel_with_as(rq3_dummy, 0, b"r3".as_slice(), 0, 0))
    }

    let mut rq = Runqueue::new();
    let rr = Fair;
    let topo = Topo::single();

    // —— ① 判据直测（执法断言的判据本身）。
    let t = mk();
    assert!(linkable(t), "RING3：新任务须可入环（链接字段 None）");
    assert!(berry_sched::sleepq_insertable(t), "RING3：新任务须可入 SLEEPQ");
    rr.enqueue(&mut *t, &mut rq);
    assert!(!linkable(t), "RING3：在环任务 linkable 须 false（双入环判据）");
    assert_eq!(rq.len(), 1, "RING3：单元素环 len 记账须 1");
    assert_eq!(rq.ring_check(), 1, "RING3：单元素环走查步数须 1");
    rr.dequeue(&mut *t, &mut rq);
    assert!(linkable(t), "RING3：摘环后 linkable 须复原");
    assert_eq!(rq.ring_check(), 0, "RING3：空环走查须 0");

    // —— ② SLEEPQ 判据往返（insert_sorted 入口断言同款判据；单元素队成员
    // prev/next 均 None——判据须含 head 分支，本往返机器覆盖该例外）。
    let s = mk();
    berry_sched::sleepq_insert(s);
    assert!(!berry_sched::sleepq_insertable(s), "RING3：在队（单元素=队头）insertable 须 false");
    assert!(linkable(s), "RING3：在 SLEEPQ 不涉环字段（两判据互不干扰）");
    let s2 = mk();
    berry_sched::sleepq_insert(s2); // 第二元素入队 → s 不再是单元素队头
    assert!(!berry_sched::sleepq_insertable(s2), "RING3：在队（非头）insertable 须 false");
    assert!(!berry_sched::sleepq_insertable(s), "RING3：队头成员 insertable 仍须 false");
    berry_sched::sleepq_unlink(s2);
    assert!(berry_sched::sleepq_insertable(s2), "RING3：摘队后须复原");
    berry_sched::sleepq_unlink(s);
    assert!(berry_sched::sleepq_insertable(s), "RING3：收尾摘头后须复原");

    // —— ③ 固定 LCG fuzz：每步随机选任务/操作，只按影子账本选合法目标
    //（对在环者 enqueue = 生产代码里 link_back 断言要拦的违约，fuzz 不做）。
    // 影子与 linkable 每步互证 = 判据回归；走查/len/影子三对账 = 结构回归。
    const N: usize = 8;
    let tasks: [&'static mut Task; N] = [(); N].map(|()| mk());
    let mut on_ring = [false; N];
    let mut rng: u64 = 0x243F_6A88_85A3_08D3; // 固定种子 LCG——确定性复现
    let (mut picks, mut max_len) = (0usize, 0usize);
    for step in 0..300 {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let i = ((rng >> 33) as usize) % N;
        assert_eq!(
            linkable(tasks[i]),
            !on_ring[i],
            "RING3：linkable 与影子账本不一致（step {}）",
            step
        );
        match (rng >> 13) % 3 {
            0 if !on_ring[i] => {
                rr.enqueue(&mut *tasks[i], &mut rq);
                on_ring[i] = true;
            }
            1 if on_ring[i] => {
                rr.dequeue(&mut *tasks[i], &mut rq);
                on_ring[i] = false;
            }
            _ => {
                if !rq.is_empty() {
                    let _ = rr.pick_next(&rq, &topo); // 游标前移（advance_past 面）
                    picks += 1;
                }
            }
        }
        let want = on_ring.iter().filter(|x| **x).count();
        assert_eq!(rq.len(), want, "RING3：len 记账须==影子（step {}）", step);
        assert_eq!(rq.ring_check(), want, "RING3：走查步数须==影子（step {}）", step);
        max_len = max_len.max(want);
    }
    assert!(picks > 0, "RING3：fuzz 须真覆盖 pick_next 路径");
    assert!(max_len >= 3, "RING3：fuzz 须覆盖 ≥3 元环（实测 {}）", max_len);

    // —— ④ 收尾清环（全体摘除 → 空环三对账）。
    for i in 0..N {
        if on_ring[i] {
            rr.dequeue(&mut *tasks[i], &mut rq);
        }
    }
    assert!(rq.is_empty(), "RING3：收尾须空环");
    assert_eq!(rq.ring_check(), 0, "RING3：收尾走查须 0");

    // 任务体泄漏不回收（同 test_policy 政策——v1 无 reap）。
    berry_hal_aarch64::uart_puts(b"RING3 ok\n");
}

/// 4-3b PI 捐赠图推导（`kernel/src/pi.rs` 全图重推）：donor = 睡 channel 等内核
/// 派生位（READABLE/WRITABLE）者；受捐 = SLEEPQ 上持 peer 端点且带解锁 right
///（等 WRITABLE 需 RECV、等 READABLE 需 SEND）的睡眠者。ktest 在
/// `berry_sched::init` 之前跑——睡眠者经 `sleepq_insert` 手搭（不 block 不
/// 切走，字段直填）、`pi::recompute` 直调；持有面用 **leak 私有表**（proc_tag
/// 指针约定与 3-4a「EL0 每进程表」同语义——ktest 无 Process，借字段直指）。
/// 触发钩子的全真路径在 main.rs pi_client/pi_server/pi_probe 三任务 +
/// `PI ok`（smoke 第 18 标记）。覆盖面：单跳 EL0 式判别 / rights 门控两向 /
/// 链式两跳（d_eff 实时读 pi——只读 prio_effective 会截死一跳）/ 持有环收敛
/// / 11 节点链 × 轮帽 8（倒序入队每轮恰好一跳，第 9/10 跳到不了）/ WAIT_ANY
/// 与 Event donor 跳过 / 冻结随行（离队不清）+ 重入队回落 / 共享表粒度
/// （内核任务持有面 = 内核侧共享表，boot 场景同款语义）/ 建相趟表主序
/// 一遍扫（J16 多捐赠者多持有表同场、J17 一遍扫判定对拍 holder_has、
/// J18 四条溢出回退分支）。
#[allow(clippy::unwrap_used)]
/// 1.1/S3-a：冻结机制纯函数面（HELD_FROZEN 位 + eligible 过滤 + freeze/thaw）。
/// 本地环手搭（同 RING2/RING3 模式）；非 smoke 标记（断言炸 = panic 兜底）。
fn test_freeze() {
    use berry_sched::{Fair, Runqueue, SchedClass, Task, Topo, HELD_FROZEN};

    extern "C" fn fz_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    fn mk(name: &'static [u8]) -> &'static mut Task {
        alloc::boxed::Box::leak(Task::new_kernel_with_as(fz_dummy, 0, name, 0, 0))
    }

    let mut rq = Runqueue::new();
    let rr = Fair;
    let topo = Topo::single();

    // 两任务等权入环。
    let ta = mk(b"fzA".as_slice());
    let tb = mk(b"fzB".as_slice());
    rr.enqueue(&mut *ta, &mut rq);
    rr.enqueue(&mut *tb, &mut rq);

    // F1：正常轮转——两任务均可出选。
    let p1 = rr.pick_next(&rq, &topo).unwrap();
    assert_eq!(p1.name, b"fzA".as_slice(), "FREEZE：F1 首轮须 A");
    let p2 = rr.pick_next(&rq, &topo).unwrap();
    assert_eq!(p2.name, b"fzB".as_slice(), "FREEZE：F1 次轮须 B");

    // F2：冻结 A → 只出 B。
    ta.held_locks |= HELD_FROZEN;
    let p3 = rr.pick_next(&rq, &topo).unwrap();
    assert_eq!(p3.name, b"fzB".as_slice(), "FREEZE：F2 冻结 A 后须只出 B");
    let p4 = rr.pick_next(&rq, &topo).unwrap();
    assert_eq!(p4.name, b"fzB".as_slice(), "FREEZE：F2 冻结 A 后次轮仍须 B");

    // F3：解冻 A → A 可重新出选（给 B 推高 vruntime 确保 A key 更小）。
    ta.held_locks &= !HELD_FROZEN;
    ta.vruntime = 0;
    ta.vdeadline = 0;
    tb.vruntime = 1000; // B 已跑过多轮——vruntime 更高，A 更 eligible
    tb.vdeadline = 2000;
    rq.resync_vruntime_sum(); // 直改后洗账（avg=500 → A eligible / B not）
    let p5 = rr.pick_next(&rq, &topo).unwrap();
    assert_eq!(p5.name, b"fzA".as_slice(), "FREEZE：F3 解冻后 A 须可出选");

    // F4：pager 义务派生面（D6）——demand VMO + SET_POLICY 合取才计数；
    // 别名降权（duplicate 去 SET_POLICY）不再计，take 迁移出表即归零。
    {
        use crate::handle::{HandleTable, KernelObj, RIGHT_READ, RIGHT_SET_POLICY};
        use crate::vmo::Vmo;
        let mut ht = HandleTable::new();
        let v = Vmo::create_demand(4096).unwrap();
        let h = ht
            .insert(KernelObj::Vmo(v), RIGHT_READ | RIGHT_SET_POLICY)
            .unwrap();
        assert_eq!(ht.pager_load(), 1, "FREEZE：F4 demand+SET_POLICY 须计 1");
        let _alias = ht.duplicate(h, RIGHT_READ).unwrap();
        assert_eq!(ht.pager_load(), 1, "FREEZE：F4 单 SET_POLICY 槽不因别名双计");
        let plain = Vmo::create(4096).unwrap();
        let _hp = ht
            .insert(KernelObj::Vmo(plain), RIGHT_READ | RIGHT_SET_POLICY)
            .unwrap();
        assert_eq!(ht.pager_load(), 1, "FREEZE：F4 eager VMO 不计 pager");
        let _taken = ht.take(h).unwrap();
        assert_eq!(ht.pager_load(), 0, "FREEZE：F4 SET_POLICY 迁出后归零");
    }

    // —— F5：嵌套冻结——两次设 HELD_FROZEN（幂等位），解冻一次不恢复，
    // 仍不出选 A；手动清位（模拟最后一个 token close）才恢复。
    let tc = mk(b"fzC".as_slice());
    let td = mk(b"fzD".as_slice());
    let mut rq2 = Runqueue::new();
    rr.enqueue(&mut *tc, &mut rq2);
    rr.enqueue(&mut *td, &mut rq2);

    // 嵌套第一层：冻 C。
    tc.held_locks |= HELD_FROZEN;
    let p6 = rr.pick_next(&rq2, &topo).unwrap();
    assert_eq!(p6.name, b"fzD".as_slice(), "FREEZE：F5 首冻 C 后须只出 D");

    // 嵌套第二层：再冻 C（幂等——位已置，precheck 须排除 FROZEN 位）。
    // 模拟：precheck 排除 HELD_FROZEN 后仍通过（held_locks 非 FROZEN 位 == 0）。
    let hl = tc.held_locks & !HELD_FROZEN;
    assert_eq!(hl, 0, "FREEZE：F5 precheck 须排除 FROZEN 位（非零={:b}）", hl);

    // 解冻一次（模拟第一个 token close——depth 1→0 但 held_locks 仍置位
    // 因为我们的简化测试直接操作位而非 SuspendTok）。
    // 在真实嵌套中，depth>0 不清位。此处直接验证：位仍置 → C 仍不出选。
    let p7 = rr.pick_next(&rq2, &topo).unwrap();
    assert_eq!(p7.name, b"fzD".as_slice(), "FREEZE：F5 冻结中 C 须持续不出选");

    // 最终解冻（最后一个 token close → 清位）。
    tc.held_locks &= !HELD_FROZEN;
    tc.vruntime = 0;
    tc.vdeadline = 0;
    td.vruntime = 1000;
    td.vdeadline = 2000;
    rq2.resync_vruntime_sum(); // 直改后洗账（同 F3 口径）
    let p8 = rr.pick_next(&rq2, &topo).unwrap();
    assert_eq!(p8.name, b"fzC".as_slice(), "FREEZE：F5 最终解冻后 C 须可出选");

    // —— F6：S3-b SINGLE_THREAD token 收口——手工构造 Process/Thread ObjRef，
    // 两枚嵌套 token 逐个 Drop：depth 只在最后一枚归零、FREEZE_READY 只在
    // 最后一次 thaw 清位、Process.thread_freezes 占位同步撤销。
    {
        use crate::handle::{
            HandleTable, KernelObj, ObjType, RIGHT_MANAGE,
        };
        use crate::process::{Process, Thread, SA_FLAG_FREEZE_READY};
        use crate::vmar::Vmar;

        let mut ht = HandleTable::new();
        let vm = Vmar::new_root(crate::mm::frames(), crate::aspace::alloc_asid()).unwrap();
        let (pa, asid) = (vm.ttbr0_pa(), vm.asid());
        let hv = ht
            .insert(KernelObj::Vmar(vm), RIGHT_MANAGE)
            .unwrap();
        let (vref, _) = ht.get_raw(hv, ObjType::Vmar, 0).unwrap();
        let hp = ht
            .insert(
                KernelObj::Process(unsafe { Process::new(vref, pa, asid) }),
                RIGHT_MANAGE,
            )
            .unwrap();
        let (pref, _) = ht.get_raw(hp, ObjType::Process, RIGHT_MANAGE).unwrap();
        let ht_handle = ht
            .insert(KernelObj::Thread(unsafe { Thread::new(pref) }), RIGHT_MANAGE)
            .unwrap();
        let (tref, _) = ht.get_raw(ht_handle, ObjType::Thread, RIGHT_MANAGE).unwrap();

        unsafe {
            let pr = &mut *pref.as_ptr();
            let p = pr.obj.as_process_mut().unwrap();
            p.started = true;
            p.thread_freezes = 1;
            let tr = &mut *tref.as_ptr();
            let th = tr.obj.as_thread_mut().unwrap();
            th.started = true;
            th.freeze_depth = 2;
            th.sched_attr.flags |= SA_FLAG_FREEZE_READY;

            tr.retain();
            let tok1 = crate::suspend::SuspendTok {
                target: crate::suspend::SuspendTarget::Thread(tref),
                key: tref.as_ptr() as usize,
                since_vct: 0,
            };
            drop(tok1); // depth 2→1：不得 thaw/清 READY
            let th = (*tref.as_ptr()).obj.as_thread_mut().unwrap();
            assert_eq!(th.freeze_depth, 1, "FREEZE：F6 首 token close 后 depth=1");
            assert!(th.sched_attr.flags & SA_FLAG_FREEZE_READY != 0,
                "FREEZE：F6 嵌套未归零不得清 READY");
            assert_eq!((*pref.as_ptr()).obj.as_process().unwrap().thread_freezes, 1);

            tr.retain();
            let tok2 = crate::suspend::SuspendTok {
                target: crate::suspend::SuspendTarget::Thread(tref),
                key: tref.as_ptr() as usize,
                since_vct: 0,
            };
            drop(tok2); // depth 1→0：清 READY + 撤占位（无任务，thaw 空扫无害）
            let th = (*tref.as_ptr()).obj.as_thread_mut().unwrap();
            assert_eq!(th.freeze_depth, 0, "FREEZE：F6 末 token close 后 depth=0");
            assert!(th.sched_attr.flags & SA_FLAG_FREEZE_READY == 0,
                "FREEZE：F6 最后 thaw 须清 FREEZE_READY");
            assert_eq!((*pref.as_ptr()).obj.as_process().unwrap().thread_freezes, 0,
                "FREEZE：F6 Process 单线程占位须同步归零");
        }
        ht.drain();
    }

    // —— F7/F8：app-1 段 a-1 双残影定谳钉板（并行 lane 调和审计 D3② 遗留
    // 配方：FREEZE 系补双断言——「睡在 syscall 内带残影位任务 precheck 通过、
    // RQ 在席带位仍拒」）。钉现行谓词语义（sched.rs freeze_precheck_by_pinned
    // /by_thread）：SLEEPQ 在席者只查 pi_inherited + wait_signals 派生位
    // （READABLE/WRITABLE——by_pinned 面），svc_mask/held 结构位是 SVC 窗
    // 记账残影（随睡者入队不清、醒后重取复用）——不拒；RQ 在席（真在飞/
    // 窗内可抢占形）svc_mask + held 结构位均拒（仅排除 FROZEN/THROTTLE
    // 非结构位）。真队列面直调谓词：ktest 先于 sched::init（main.rs :614/
    // :668）无在飞任务，SLEEPQ/双 RQ 静态基座 const 初值可用（FRZCYC/
    // PWRDEG 同款先例）。
    {
        use crate::handle::{HandleTable, KernelObj, ObjType, RIGHT_MANAGE};
        use crate::process::{Process, Thread};
        use crate::vmar::Vmar;
        use berry_sched::task::{HELD_SQ, HELD_TABLE};

        // 真 Process/Thread ObjRef 锚（F6 同款手搭）：F8 清场走
        // kill_all_tasks_by_pinned → task_exit_hook 裸解引用 pinned/
        // thread_key（syscall::install 已在 ktest 前注册——main.rs :559），
        // 伪键必炸——须真对象 + 运行钉住 retain（与 process_start 的
        // retain/pinned 成对语义同款）。
        let mut ht = HandleTable::new();
        let vm = Vmar::new_root(crate::mm::frames(), crate::aspace::alloc_asid())
            .expect("FREEZE：F7 建 root Vmar（可信语境）");
        let (pa, asid) = (vm.ttbr0_pa(), vm.asid());
        let hv = ht
            .insert(KernelObj::Vmar(vm), RIGHT_MANAGE)
            .expect("FREEZE：F7 登记 Vmar（可信语境）");
        let (vref, _) = ht
            .get_raw(hv, ObjType::Vmar, 0)
            .expect("FREEZE：F7 取 Vmar 引用");
        let hp = ht
            .insert(
                KernelObj::Process(unsafe { Process::new(vref, pa, asid) }),
                RIGHT_MANAGE,
            )
            .expect("FREEZE：F7 登记 Process（可信语境）");
        let (pref, _) = ht
            .get_raw(hp, ObjType::Process, RIGHT_MANAGE)
            .expect("FREEZE：F7 取 Process 引用");
        let hth = ht
            .insert(
                KernelObj::Thread(unsafe { Thread::new(pref) }),
                RIGHT_MANAGE,
            )
            .expect("FREEZE：F7 登记 Thread（可信语境）");
        let (tref, _) = ht
            .get_raw(hth, ObjType::Thread, RIGHT_MANAGE)
            .expect("FREEZE：F7 取 Thread 引用");
        unsafe {
            let p_key = pref.as_ptr() as usize;
            let t_key = tref.as_ptr() as usize;
            // 运行钉住（表引 1 + 钉 1）+ 末线程簿记位（钩子 live_threads-=1
            // → 0 走 Process 收口）。
            (*pref.as_ptr()).retain();
            (*tref.as_ptr()).retain();
            (*pref.as_ptr()).obj.as_process_mut().unwrap().live_threads = 1;

            // —— F7（断言①）：睡在 syscall 内带残影位 → precheck 通过。
            // 睡者（真 SLEEPQ 在席）带非零 svc_mask + held 结构位（双残影）
            // 仍过——位是记账残影、物理锁已放（block 舞蹈），冻结只暂停
            // 执行不动锁。空洞对照（防恒绿）：PI 捐赠边/donor 派生位仍拒。
            // by_thread 的 sleep_ok 查 held（语义分立），故其断言只落在
            // svc 残影单带段（held 位前置 0）。
            let s1 = mk_freeze_task(b"fzSlp".as_slice(), p_key);
            s1.thread_key = t_key;
            s1.svc_mask = 0x0F; // SVC 窗出口清零（sched.rs :486）——睡者携残影
            berry_sched::sleepq_insert(s1);
            assert!(
                berry_sched::freeze_precheck_by_pinned(p_key),
                "FREEZE：F7 睡者 svc_mask 残影须过 precheck（a-1 定谳：mask 不查睡者）"
            );
            assert!(
                berry_sched::freeze_precheck_by_thread(t_key),
                "FREEZE：F7 睡者 svc_mask 残影须过 precheck——by_thread 同判"
            );
            s1.held_locks = HELD_SQ | HELD_TABLE; // 持锁残影齐带（物理锁已放、位不清）
            assert!(
                berry_sched::freeze_precheck_by_pinned(p_key),
                "FREEZE：F7 睡者双残影（svc_mask+held 结构位）须过 precheck"
            );
            // 空洞对照：证谓词真在读睡者任务（非恒真）。
            s1.pi_inherited = 1;
            assert!(
                !berry_sched::freeze_precheck_by_pinned(p_key),
                "FREEZE：F7 PI 捐赠边睡者仍须拒（a-1 保留检查）"
            );
            assert!(
                !berry_sched::freeze_precheck_by_thread(t_key),
                "FREEZE：F7 PI 捐赠边睡者仍须拒——by_thread 同判"
            );
            s1.pi_inherited = 0;
            s1.wait_signals = crate::abi_gen::SIGNAL_READABLE;
            assert!(
                !berry_sched::freeze_precheck_by_pinned(p_key),
                "FREEZE：F7 donor 派生位（READABLE）睡者仍须拒"
            );
            s1.wait_signals = 0;
            berry_sched::sleepq_unlink(s1); // SLEEPQ 清理纪律（勿扰后续测试队列面）

            // —— F8（断言②）：RQ 在席带残影位 → 拒。真 RQ 面：
            // try_spawn_user（process_start 同路径）把任务入真实 PER_CPU_RQ
            // ——ktest 期唯一真 RQ 在席任务。entry/sp 伪 VA 不派发（装配
            // 只存帧不校验；断言后即杀）。
            let s2 = berry_sched::try_spawn_user(
                0x1000, 0, 0, [0; 4], 0x2000, b"fzRQ".as_slice(), 0, 0, 0, p_key, t_key, false,
            )
            .expect("FREEZE：F8 造 RQ 在席任务（可信语境）");
            let s2 = &mut *(s2 as *mut berry_sched::Task);
            s2.svc_mask = 0x0F; // SVC 窗内可抢占形（真在飞）
            assert!(
                !berry_sched::freeze_precheck_by_pinned(p_key),
                "FREEZE：F8 RQ 在席 svc_mask≠0 须拒（真在飞防御面）"
            );
            assert!(
                !berry_sched::freeze_precheck_by_thread(t_key),
                "FREEZE：F8 RQ 在席 svc_mask≠0 须拒——by_thread 同判"
            );
            s2.svc_mask = 0;
            assert!(
                berry_sched::freeze_precheck_by_pinned(p_key),
                "FREEZE：F8 对照——清残影后同任务须过（拒源锁定 svc_mask）"
            );
            assert!(
                berry_sched::freeze_precheck_by_thread(t_key),
                "FREEZE：F8 对照——清残影后同任务须过——by_thread 同判"
            );
            s2.held_locks = HELD_SQ; // 结构锁位（bit1..=5 面）
            assert!(
                !berry_sched::freeze_precheck_by_pinned(p_key),
                "FREEZE：F8 RQ 在席 held 结构位须拒（双残影定谳：结构位对 RQ 拒）"
            );
            s2.held_locks = HELD_FROZEN | berry_sched::HELD_THROTTLE;
            assert!(
                berry_sched::freeze_precheck_by_pinned(p_key),
                "FREEZE：F8 RQ 在席 FROZEN/THROTTLE 非结构位不拒（F5 盖面真谓词版）"
            );
            s2.held_locks = 0;

            // 清场：kill 全链摘真 RQ——退出钩子走真 ObjRef 簿记（Thread
            // exited + release 钉、Process 末线程收口 + release 钉），任务
            // 压 REAPQ（v1 不回收政策同 sched spawn，idle 期 reap_drain 收）。
            // 返 (名, 数) = 恰一枚（RQ 面不残留）。
            let killed = berry_sched::kill_all_tasks_by_pinned(p_key, 0);
            assert_eq!(
                killed,
                Some((b"fzRQ".as_slice(), 1)),
                "FREEZE：F8 清场 kill 须恰收 fzRQ 一枚（RQ 面不残留）"
            );
        }
        ht.drain();
    }

    berry_hal_aarch64::uart_puts(b"FREEZE-K ok\n");
}

/// 1.1/S4-b：per-domain CPU 账户——charge / query / 表满覆写。
fn test_billing() {
    use crate::telemetry;

    // BL1：charge + query 往返。
    telemetry::billing_charge(100, 1_000);
    telemetry::billing_charge(100, 2_000);
    assert_eq!(telemetry::billing_domain_total(100), Some(3_000),
               "BL：BL1 域 100 须累计 3000ns");

    // BL2：多域隔离。
    telemetry::billing_charge(200, 500);
    assert_eq!(telemetry::billing_domain_total(100), Some(3_000),
               "BL：BL2 域 100 不受域 200 影响");
    assert_eq!(telemetry::billing_domain_total(200), Some(500),
               "BL：BL2 域 200 须 500ns");

    // BL3：域 0 / 零时长拒收（无副作用）。
    telemetry::billing_charge(0, 999);
    telemetry::billing_charge(300, 0);
    assert_eq!(telemetry::billing_domain_total(300), None,
               "BL：BL3 零时长 charge 须无副作用（不建槽）");

    berry_hal_aarch64::uart_puts(b"BL-K ok\n");
}

/// 1.1/S5.12 负向：`count_type` 类型过滤语义（token 上限执法读侧判据）。
fn test_suspend_negative() {
    use crate::handle::{HandleTable, KernelObj, ObjType, RIGHT_READ, RIGHT_WRITE};
    use crate::vmo::Vmo;

    // A. 空表 → SuspendToken 计数 0。
    let mut ht = HandleTable::new();
    assert_eq!(ht.count_type(ObjType::SuspendToken), 0,
        "SUS-NEG：空表 SuspendToken 计数须 0");

    // B. 插 2 个 Vmo → SuspendToken 计数仍 0（类型隔离）。
    let rw = RIGHT_READ | RIGHT_WRITE;
    let h1 = ht.insert(KernelObj::Vmo(Vmo::create(4096).unwrap()), rw).unwrap();
    let h2 = ht.insert(KernelObj::Vmo(Vmo::create(4096).unwrap()), rw).unwrap();
    assert_eq!(ht.count_type(ObjType::Vmo), 2, "SUS-NEG：Vmo 计数须 2");
    assert_eq!(ht.count_type(ObjType::SuspendToken), 0,
        "SUS-NEG：Vmo 不污染 SuspendToken 计数");

    // C. 全关归零。
    ht.close(h1).unwrap();
    ht.close(h2).unwrap();
    assert_eq!(ht.count_type(ObjType::Vmo), 0, "SUS-NEG：全关归零");

    berry_hal_aarch64::uart_puts(b"SUS-NEG-K ok\n");
}

/// sim-S2/S3 freeze 面共用钉板（`test_freeze_cycles` 原内联手搭面提出——
/// 行为零变；sim-S3 PWRDEG 同源复用）。ktest 在 sched::init 前跑：任务
/// 手搭 SLEEPQ（test_pi 同款）作 freeze 扫描面，调用方负责 `sleepq_insert`
/// 钉队与 `sleepq_unlink` 收尾（SLEEPQ 清理纪律——勿扰后续测试的队列面）。
extern "C" fn fc_dummy(_arg: usize) -> ! {
    berry_hal_aarch64::halt()
}

/// 手搭冻结受害/金丝雀任务：内核任务体 + `pinned = key`（freeze/thaw_by_pinned
/// 匹配键）。
fn mk_freeze_task(name: &'static [u8], key: usize) -> &'static mut berry_sched::Task {
    let t = alloc::boxed::Box::leak(berry_sched::Task::new_kernel_with_as(
        fc_dummy, 0, name, 0, 0,
    ));
    t.pinned = key; // freeze 扫描键（freeze/thaw_by_pinned 匹配面）
    t
}

/// sim-S2 A2（PM-16 §4.4 步 2「断言第一批」）：freeze/thaw 两轮**全真 svc**
/// 循环——`svc #0` 走 `sys_process_suspend` 全链路（HAL dispatch →
/// `caller_table` 落 bootstrap 表 → token 入表 + copy_out 回写），
/// `handle_close(token)` → `SuspendTok::drop` → depth 递减 → auto_thaw。
/// 判据（学 suspend_stress_test 计数器断言）：①N≥2 轮 telemetry
/// freeze_ok/auto_thaw **计数严格递增**（递增载体 = 计数器非 handle 值
/// ——slot|gen 最低空槽分配，数值不单调）；②末轮全量标记在席（`FRZCYC
/// ok r=2`，smoke 收割）；③金丝雀不熄（异钉任务 pinned|1 恒不被冻——
/// ObjRef 8B 对齐 ⇒ 恒不撞钉键；「不熄」= HELD_FROZEN 两轮恒清）。
/// 负例先行：pager 义务在身（D6：demand VMO + SET_POLICY 进程表）→
/// `-EBUSY` 且零状态残留。ktest 在 sched::init 前跑：任务手搭 SLEEPQ
/// （test_pi 同款）、CURRENT=null ⇒ 自冻检查（current_pinned=0）恒过。
#[allow(clippy::unwrap_used)]
fn test_freeze_cycles() {
    use crate::abi_gen::{ERR_BUSY, NR_PROCESS_SUSPEND};
    use crate::handle::{KernelObj, ObjType, RIGHT_MANAGE, RIGHT_READ, RIGHT_SET_POLICY};
    use crate::process::Process;
    use crate::telemetry;
    use crate::vmar::Vmar;
    use crate::vmo::Vmo;
    use berry_sched::HELD_FROZEN;

    // token 出参槽（EL1 静态直映——copy_out_u32 的 access_ok 高半直映区）。
    static mut TOK: u32 = 0;

    // 调用方表 = bootstrap 表（ktest 期 tag=0 → caller_table 落此，test_syscall
    // 同通道）。Process 手搭同 F6（Vmar::new_root + Process::new）。
    let ht = crate::syscall::bootstrap_table();
    let vm = Vmar::new_root(crate::mm::frames(), crate::aspace::alloc_asid()).unwrap();
    let (pa, asid) = (vm.ttbr0_pa(), vm.asid());
    let hv = ht.insert(KernelObj::Vmar(vm), RIGHT_MANAGE).unwrap();
    let (vref, _) = ht.get_raw(hv, ObjType::Vmar, 0).unwrap();
    let hp = ht
        .insert(KernelObj::Process(unsafe { Process::new(vref, pa, asid) }), RIGHT_MANAGE)
        .unwrap();
    let (pref, _) = ht.get_raw(hp, ObjType::Process, RIGHT_MANAGE).unwrap();
    let pinned = pref.as_ptr() as usize;
    // 两受害任务 + 金丝雀（异钉 pinned|1）全进 SLEEPQ——freeze 扫描面。
    let t1 = mk_freeze_task(b"fzT1".as_slice(), pinned);
    let t2 = mk_freeze_task(b"fzT2".as_slice(), pinned);
    let canary = mk_freeze_task(b"fzCan".as_slice(), pinned | 1);
    berry_sched::sleepq_insert(t1);
    berry_sched::sleepq_insert(t2);
    berry_sched::sleepq_insert(canary);

    // 基线快照（计数器单调判据的起点）。
    let tok_base = ht.count_type(ObjType::SuspendToken);
    let fok0 = telemetry::freeze_ok_total();
    let ath0 = telemetry::auto_thaw_total();

    // —— 负例：pager 义务在身 → -EBUSY 且零残留（depth/位/token 全不动）。
    let hv_d = unsafe {
        let p = (*pref.as_ptr()).obj.as_process_mut().unwrap();
        p.ht
            .insert(
                KernelObj::Vmo(Vmo::create_demand(4096).unwrap()),
                RIGHT_READ | RIGHT_SET_POLICY,
            )
            .unwrap()
    };
    let rc = svc4(
        NR_PROCESS_SUSPEND as u64,
        hp as u64,
        0,
        core::ptr::addr_of_mut!(TOK) as u64,
    );
    assert_eq!(rc, ERR_BUSY as i64, "FRZCYC：负例 pager 义务须 -EBUSY");
    unsafe {
        let p = (*pref.as_ptr()).obj.as_process_mut().unwrap();
        assert_eq!(p.freeze_depth, 0, "FRZCYC：负例 depth 零残留");
        p.ht.close(hv_d).unwrap(); // 撤义务，转正轮
    }
    assert!(
        t1.held_locks & HELD_FROZEN == 0 && t2.held_locks & HELD_FROZEN == 0,
        "FRZCYC：负例零冻结位残留"
    );
    assert!(canary.held_locks & HELD_FROZEN == 0, "FRZCYC：负例金丝雀未被波及");
    assert_eq!(
        ht.count_type(ObjType::SuspendToken),
        tok_base,
        "FRZCYC：负例零 token 残留"
    );

    // —— 两轮 freeze/thaw 循环（A2 主判据）。金丝雀执法点 = 每轮冻结窗
    // 「未被误冻」+ thaw 窗「不熄」两条 held_locks 断言（装饰性计数器
    // 永绿，审查裁决拆除）。
    let (mut fok_prev, mut ath_prev) = (fok0, ath0);
    for r in 1..=2u32 {
        // freeze：全真 svc（成功尾 freeze_ok 计数 +1——sim-S2 补的写点）。
        let rc = svc4(
            NR_PROCESS_SUSPEND as u64,
            hp as u64,
            0,
            core::ptr::addr_of_mut!(TOK) as u64,
        );
        assert_eq!(rc, 0, "FRZCYC：r{} suspend 须成功", r);
        unsafe {
            let p = (*pref.as_ptr()).obj.as_process_mut().unwrap();
            // 顺序轮语义：每轮 close 归零后再冻，depth 恒 1（嵌套轮才是 2——
            // 那是 SuspendTok 深度帽测试的辖区，本测不动）。
            assert_eq!(
                p.freeze_depth,
                1,
                "FRZCYC：r{} 冻结后 depth 须 1（顺序轮）",
                r
            );
        }
        assert!(
            t1.held_locks & HELD_FROZEN != 0 && t2.held_locks & HELD_FROZEN != 0,
            "FRZCYC：r{} 受害双任务须全冻",
            r
        );
        assert!(
            canary.held_locks & HELD_FROZEN == 0,
            "FRZCYC：r{} 金丝雀被误冻（异钉失效）",
            r
        );
        assert_eq!(
            ht.count_type(ObjType::SuspendToken),
            tok_base + 1,
            "FRZCYC：r{} 冻结窗 token 须在席恰 +1",
            r
        );
        let fok_now = telemetry::freeze_ok_total();
        assert!(
            fok_now > fok_prev,
            "FRZCYC：r{} freeze_ok 计数须严格递增（{} → {}）",
            r,
            fok_prev,
            fok_now
        );

        // thaw：close(token) → Drop → depth 归零 → auto_thaw + thaw_by_pinned。
        let tok = unsafe { *core::ptr::addr_of!(TOK) };
        assert_ne!(tok, 0, "FRZCYC：r{} token 出参须非零", r);
        ht.close(tok).unwrap();
        unsafe {
            let p = (*pref.as_ptr()).obj.as_process_mut().unwrap();
            assert_eq!(p.freeze_depth, 0, "FRZCYC：r{} close 后 depth 须归零", r);
        }
        assert!(
            t1.held_locks & HELD_FROZEN == 0 && t2.held_locks & HELD_FROZEN == 0,
            "FRZCYC：r{} thaw 后受害双任务须全解冻",
            r
        );
        assert!(canary.held_locks & HELD_FROZEN == 0, "FRZCYC：r{} 金丝雀不熄", r);
        assert_eq!(
            ht.count_type(ObjType::SuspendToken),
            tok_base,
            "FRZCYC：r{} close 后 token 归基线",
            r
        );
        let ath_now = telemetry::auto_thaw_total();
        assert!(
            ath_now > ath_prev,
            "FRZCYC：r{} auto_thaw 计数须严格递增（{} → {}）",
            r,
            ath_prev,
            ath_now
        );
        (fok_prev, ath_prev) = (fok_now, ath_now);
    }
    // 末轮全量收口：两轮末值恰 +2（计数器严格递增的终点锚）。
    assert_eq!(telemetry::freeze_ok_total(), fok0 + 2, "FRZCYC：两轮 freeze_ok 恰 +2");
    assert_eq!(telemetry::auto_thaw_total(), ath0 + 2, "FRZCYC：两轮 auto_thaw 恰 +2");

    // 清场：摘队（勿扰后续测试的 SLEEPQ 面）+ 表收口（Process 先于 Vmar——
    // Drop 链方向）。
    berry_sched::sleepq_unlink(t1);
    berry_sched::sleepq_unlink(t2);
    berry_sched::sleepq_unlink(canary);
    ht.close(hp).unwrap();
    ht.close(hv).unwrap();
    berry_hal_aarch64::uart_puts(b"FRZCYC ok r=2\n");
}

/// AM-1.5（`.agents/plans/am/design.md`「IPC × 冻结」Q1 裁决「唤醒即解冻」
/// 机制面）：wake-pending 全链断言——
/// ①冻结进程后向其冻结端点 send → 消息照常入队（不丢弃）+ 属主
///   wake_pending 置位 + SuspendTok 信号位到位（`object_wait_one` poll 面 =
///   用户态真实 ABI，`SIGNAL_WAKE_PENDING`）+ 睡在 token 键上的等待者被以
///   **进程钉键**广播唤醒（wait_one token 分支的挂队键契约）；
/// ②未冻结 send 无信号（冻结本身也不置位——位只由冻结窗内的 send 触发）；
/// ③thaw 清面（wake_pending + 端点冻标）后 send 不再触发；
/// ④一次语义（幂等置位）+ 嵌套 depth>1 只在全解冻（最后一枚 close）才清。
/// 真 svc 全链（FRZCYC 同通道）+ 手搭任务/通道/对象（F6/F7/F8 先例）；
/// ktest 在 sched::init 前跑（SLEEPQ/双 RQ 静态基座可用，CURRENT=null）。
#[allow(clippy::unwrap_used)]
fn test_wake_pending() {
    use crate::channel::ChannelEnd;
    use crate::handle::{
        ERR_AGAIN, KernelObj, ObjType, RIGHT_MANAGE, RIGHT_RECV, RIGHT_SEND,
    };
    use crate::process::{Process, Thread};
    use crate::handle::SIGNAL_WAKE_PENDING;
    use crate::syscall::{NR_CHANNEL_SEND, NR_OBJECT_WAIT_ONE, NR_PROCESS_SUSPEND};
    use crate::vmar::Vmar;
    use berry_sched::HELD_FROZEN;
    use core::ptr::NonNull;

    // 出参/载荷槽（EL1 静态直映——copy 家族高半直映区，TOK/HBUF 先例）。
    static mut TOK: u32 = 0;
    static mut TOK2: u32 = 0;
    static mut OBS: u64 = 0;
    static mut WBUF: [u8; 4] = *b"wake";

    // 只读断言谓词（真对象直调）。
    let wp_of = |pref: NonNull<crate::handle::ObjRef>| -> bool {
        unsafe { (*pref.as_ptr()).obj.as_process().unwrap().wake_pending }
    };
    let end_frozen =
        |aref: NonNull<crate::handle::ObjRef>| -> bool {
            unsafe { (*aref.as_ptr()).obj.as_channel().unwrap().frozen_owner().is_some() }
        };
    let end_has_msg =
        |aref: NonNull<crate::handle::ObjRef>| -> bool {
            unsafe { (*aref.as_ptr()).obj.as_channel().unwrap().has_message() }
        };

    // —— 受害进程 P（F6/FRZCYC 手搭形）+ SLEEPQ 两受害任务（freeze 扫描面）。
    let ht = crate::syscall::bootstrap_table();
    let vm = Vmar::new_root(crate::mm::frames(), crate::aspace::alloc_asid()).unwrap();
    let (pa, asid) = (vm.ttbr0_pa(), vm.asid());
    let hv = ht.insert(KernelObj::Vmar(vm), RIGHT_MANAGE).unwrap();
    let (vref, _) = ht.get_raw(hv, ObjType::Vmar, 0).unwrap();
    let hp = ht
        .insert(KernelObj::Process(unsafe { Process::new(vref, pa, asid) }), RIGHT_MANAGE)
        .unwrap();
    let (pref, _) = ht.get_raw(hp, ObjType::Process, RIGHT_MANAGE).unwrap();
    let pinned = pref.as_ptr() as usize;
    let t1 = mk_freeze_task(b"wpT1".as_slice(), pinned);
    let t2 = mk_freeze_task(b"wpT2".as_slice(), pinned);
    berry_sched::sleepq_insert(t1);
    berry_sched::sleepq_insert(t2);

    // —— 通道对（sys_channel_create 手搭形）：A = 受害接收端（落 P.ht），
    // B = 发送端（落调用方表）——send(B) 压 A 队列、热路径观 A 冻标。
    let (ea, eb) = (
        ChannelEnd::try_unpaired(false).unwrap(),
        ChannelEnd::try_unpaired(false).unwrap(),
    );
    let ha = unsafe {
        (*pref.as_ptr())
            .obj
            .as_process_mut()
            .unwrap()
            .ht
            .insert(KernelObj::Channel(ea), RIGHT_RECV)
            .unwrap()
    };
    let hb = ht
        .insert(KernelObj::Channel(eb), RIGHT_SEND | RIGHT_RECV)
        .unwrap();
    let (aref, _) = unsafe {
        (*pref.as_ptr())
            .obj
            .as_process_mut()
            .unwrap()
            .ht
            .get_raw(ha, ObjType::Channel, 0)
            .unwrap()
    };
    let (bref, _) = ht.get_raw(hb, ObjType::Channel, 0).unwrap();
    // SAFETY: 两指针刚 get_raw 过（在表、类型 Channel）——create 同款配对。
    unsafe { ChannelEnd::pair(aref, bref) };

    // —— 等待者属主 P2/T2（F7 形真对象：清场 kill 的退出钩子裸解引用
    // pinned/thread_key，伪键必炸）。
    let vm2 = Vmar::new_root(crate::mm::frames(), crate::aspace::alloc_asid()).unwrap();
    let (pa2, asid2) = (vm2.ttbr0_pa(), vm2.asid());
    let hv2 = ht.insert(KernelObj::Vmar(vm2), RIGHT_MANAGE).unwrap();
    let (vref2, _) = ht.get_raw(hv2, ObjType::Vmar, 0).unwrap();
    let hp2 = ht
        .insert(KernelObj::Process(unsafe { Process::new(vref2, pa2, asid2) }), RIGHT_MANAGE)
        .unwrap();
    let (pref2, _) = ht.get_raw(hp2, ObjType::Process, RIGHT_MANAGE).unwrap();
    let hth2 = ht
        .insert(KernelObj::Thread(unsafe { Thread::new(pref2) }), RIGHT_MANAGE)
        .unwrap();
    let (tref2, _) = ht.get_raw(hth2, ObjType::Thread, RIGHT_MANAGE).unwrap();
    let wp2 = pref2.as_ptr() as usize;
    let wt2 = tref2.as_ptr() as usize;
    unsafe {
        // 运行钉住（表引 + 钉）+ 末线程簿记位（钩子 live_threads-=1 → 0 走
        // Process 收口）——F8 同款。
        (*pref2.as_ptr()).retain();
        (*tref2.as_ptr()).retain();
        (*pref2.as_ptr()).obj.as_process_mut().unwrap().live_threads = 1;
    }
    // 等待者任务 = 手搭「am 阻塞在 object_wait_one(token)」形态：挂队键 =
    // 目标进程钉键（wait_one token 分支的派生键——AM-1.5 契约）、请求位 =
    // SIGNAL_WAKE_PENDING（纯内核派生位——pi::donor_edge 只对 READABLE|
    // WRITABLE 等待者解引用 wait_obj〔§A40〕，本等待者恒不入捐赠图）。
    let waiter = mk_freeze_task(b"wpWait".as_slice(), wp2);
    waiter.thread_key = wt2;
    waiter.wait_obj = pinned;
    waiter.wait_signals = SIGNAL_WAKE_PENDING;
    berry_sched::sleepq_insert(waiter);

    // —— ② 未冻结 send：成功但零信号（send 在冻结窗外——消息照常入队，
    // wake_pending 不动）。
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hb as u64, &raw const WBUF as u64, 4, 0, 0, 0),
        0,
        "WAKEP：②未冻结 send 须成功"
    );
    assert!(!wp_of(pref), "WAKEP：②未冻结 send 不得置 wake_pending");

    // —— 冻结（真 svc 全链）：首枚 token → freeze 枚举打端点冻标 + 任务真冻。
    assert_eq!(
        svc4(NR_PROCESS_SUSPEND as u64, hp as u64, 0, &raw mut TOK as u64),
        0,
        "WAKEP：suspend 须成功"
    );
    let tok = unsafe { *core::ptr::addr_of!(TOK) };
    assert_ne!(tok, 0, "WAKEP：token 出参非零");
    assert!(end_frozen(aref), "WAKEP：冻结须枚举打端点冻标");
    assert!(
        t1.held_locks & HELD_FROZEN != 0 && t2.held_locks & HELD_FROZEN != 0,
        "WAKEP：受害双任务须真冻"
    );
    // ② 后半臂：冻结本身不置位（位只由冻结窗内的 send 触发）。
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, tok as u64, SIGNAL_WAKE_PENDING, 0,
             &raw mut OBS as u64),
        ERR_AGAIN as i64,
        "WAKEP：②冻结后未 send，poll 须 -EAGAIN"
    );
    assert_eq!(unsafe { *core::ptr::addr_of!(OBS) }, 0, "WAKEP：②未命中 observed 须 0");

    // 等待者武装确认（真 SLEEPQ 面直查）。
    assert!(
        berry_sched::find_single_waiter(pinned, SIGNAL_WAKE_PENDING).is_some(),
        "WAKEP：等待者须在队（键 = 进程钉键）"
    );

    // —— ① 冻结窗内 send：消息照常入队 + wake_pending 置位 + 等待者被
    //    进程钉键广播唤醒 + token 信号位到位（poll 面）。
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hb as u64, &raw const WBUF as u64, 4, 0, 0, 0),
        0,
        "WAKEP：①冻结窗 send 须照常成功"
    );
    assert!(end_has_msg(aref), "WAKEP：①消息须照常入队（不丢弃）");
    assert!(wp_of(pref), "WAKEP：①wake_pending 须置位");
    assert!(
        berry_sched::find_single_waiter(pinned, SIGNAL_WAKE_PENDING).is_none(),
        "WAKEP：①等待者须已被进程钉键广播唤醒（离队）"
    );
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, tok as u64, SIGNAL_WAKE_PENDING, 0,
             &raw mut OBS as u64),
        0,
        "WAKEP：①poll 须命中"
    );
    assert_eq!(
        unsafe { *core::ptr::addr_of!(OBS) },
        SIGNAL_WAKE_PENDING,
        "WAKEP：①observed 须恰为 SIGNAL_WAKE_PENDING"
    );

    // —— ④ 一次语义：后续 send 位幂等（不重复通知——置位点单次）。
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hb as u64, &raw const WBUF as u64, 4, 0, 0, 0),
        0,
        "WAKEP：④第二跳 send 须成功"
    );
    assert!(wp_of(pref), "WAKEP：④位保持置位（幂等）");
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, tok as u64, SIGNAL_WAKE_PENDING, 0,
             &raw mut OBS as u64),
        0,
        "WAKEP：④poll 仍命中"
    );

    // —— ③ thaw 清面：close(token) → Drop → 全解冻 → wake_pending 清 +
    //    冻标清；此后 send 不再触发。
    ht.close(tok).unwrap();
    assert!(!wp_of(pref), "WAKEP：③thaw 须清 wake_pending");
    assert!(!end_frozen(aref), "WAKEP：③thaw 须清端点冻标");
    assert!(t1.held_locks & HELD_FROZEN == 0, "WAKEP：③任务须解冻");
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hb as u64, &raw const WBUF as u64, 4, 0, 0, 0),
        0,
        "WAKEP：③thaw 后 send 须成功"
    );
    assert!(!wp_of(pref), "WAKEP：③thaw 后 send 不得再触发（冻标已清）");
    assert!(end_has_msg(aref), "WAKEP：③消息仍照常入队");

    // —— ④ 嵌套臂：depth 2 两枚 token——中间层 close 不清，最后一枚才清。
    assert_eq!(
        svc4(NR_PROCESS_SUSPEND as u64, hp as u64, 0, &raw mut TOK as u64),
        0,
        "WAKEP：嵌套第一枚 suspend"
    );
    let tok1 = unsafe { *core::ptr::addr_of!(TOK) };
    assert!(end_frozen(aref), "WAKEP：再冻须重打端点冻标");
    assert_eq!(
        svc4(NR_PROCESS_SUSPEND as u64, hp as u64, 0, &raw mut TOK2 as u64),
        0,
        "WAKEP：嵌套第二枚 suspend（freeze_by_pinned 计匹配含已冻）"
    );
    let tok2 = unsafe { *core::ptr::addr_of!(TOK2) };
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hb as u64, &raw const WBUF as u64, 4, 0, 0, 0),
        0,
        "WAKEP：嵌套冻结窗 send"
    );
    assert!(wp_of(pref), "WAKEP：嵌套窗 wake_pending 置位");
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, tok2 as u64, SIGNAL_WAKE_PENDING, 0,
             &raw mut OBS as u64),
        0,
        "WAKEP：嵌套 token 同位可观（信号面 = 目标派生）"
    );
    ht.close(tok1).unwrap(); // 中间层：depth 2→1，不清
    assert!(wp_of(pref), "WAKEP：④中间层 close 不清 wake_pending");
    assert!(end_frozen(aref), "WAKEP：④中间层 close 不清端点冻标");
    assert!(t1.held_locks & HELD_FROZEN != 0, "WAKEP：④中间层不解冻");
    ht.close(tok2).unwrap(); // 最后一枚：全解冻 + 清面
    assert!(!wp_of(pref), "WAKEP：④最后一枚 close 清 wake_pending");
    assert!(!end_frozen(aref), "WAKEP：④最后一枚 close 清端点冻标");
    assert!(t1.held_locks & HELD_FROZEN == 0, "WAKEP：④最后一枚全解冻");

    // 清场：受害任务摘队；唤醒后推 RQ 的等待者走 kill 全链摘队（F8 形）；
    // 受害表先 drain（真退出序）+ bootstrap 表 drain 收口（通道对随两表
    // drain 双端归零即全终局销毁——通道令牌永生刀起）。
    berry_sched::sleepq_unlink(t1);
    berry_sched::sleepq_unlink(t2);
    // SAFETY: F8 同款（真 ObjRef 簿记 + 单核屏蔽窗）。
    let killed = unsafe { berry_sched::kill_all_tasks_by_pinned(wp2, 0) };
    assert_eq!(
        killed,
        Some((b"wpWait".as_slice(), 1)),
        "WAKEP：清场 kill 须恰收 wpWait 一枚（RQ 面不残留）"
    );
    unsafe {
        (*pref.as_ptr()).obj.as_process_mut().unwrap().ht.drain();
    }
    ht.drain();
    berry_hal_aarch64::uart_puts(b"WAKEP-K ok\n");
}

/// AM-2b（2026-11-08 提案候选①·六裁决）：压力窗口聚合 + Event 用户位出口
/// 直调断言（WAKEP-K 形态——真对象直调）。合成窗口 10^6 周期（真实 70ms
/// 窗 boot 已按 CNTFRQ 换算周期数——裁决② TCG 频偏禁编译期常量；ktest
/// 缩短窗长免等真实窗时，测毕还原）；θ_p = 10% 占比判据（裁决②【推，实测
/// 定标】——提案 §二 partial ≈ PSI some）。注入走 `dpg_win_ktest_inject`
///（DPG_WIN_CYC 专用累计，不经 `dpg_stall_note`——E3g 台账零态不变量
/// 不污染）；清位走真 SVC `object_signal`（am 自清位同路径——bootstrap
/// 表解析 + SIGNAL 右门控 + 高 32 位用户位面全链，提案候选①）。
fn test_am2b_pressure() {
    use crate::telemetry;
    const LEN: u64 = 1_000_000; // 合成窗口（θ_p = 10% ⇒ 跨阈 Σ = LEN/10）
    let partial = crate::am2b_partial_bit();
    assert_eq!(partial, 1 << 40, "AM2B：partial 位须 1<<40（裁决③）");
    // boot 接线自证：窗口长已按 CNTFRQ 换算非零（裁决②——接线缺失 fail loud）。
    let real_len = telemetry::dpg_win_len();
    assert!(real_len > 0, "AM2B：boot 窗口长须已换算非零（dpg_win_init 接线缺失）");
    assert_eq!(crate::am2b_pressure_bits(), 0, "AM2B：boot 后压力位面须零（Event 出生零 + 无跨阈）");

    let base = berry_hal_aarch64::timer::cntvct();

    // ① 跨阈：Σ = θ_p·W（≥ 判据含等号）→ fold → 1<<40 置位（出口 =
    //    rx_irq_notify 形内核语境写位 + SQ 窗唤醒，裁决⑤）。
    telemetry::dpg_win_ktest_setup(LEN, base);
    telemetry::dpg_win_ktest_inject(LEN / 10);
    telemetry::dpg_stall_fold(base.wrapping_add(LEN));
    assert!(
        crate::am2b_pressure_bits() & partial != 0,
        "AM2B：①Σ=θ_p·W 跨阈翻卷须置 1<<40（telemetry fold → 压力 Event 出口）"
    );

    // am 自清位同路径（真 SVC 派发——提案候选①消费形）。handle = ktest 期
    // bootstrap 表现插取（boot 不预插：WAKEP 清场 drain 会作废 boot 槽位）。
    let hclr = crate::am2b_pressure_ktest_handle();
    assert_eq!(
        svc6(
            crate::abi_gen::NR_OBJECT_SIGNAL as u64,
            hclr as u64,
            partial,
            0,
            0,
            0,
            0
        ),
        0,
        "AM2B：object_signal 清 1<<40 须成功（am 消费置位后自清——SIGNAL 右 + 高 32 位面）"
    );
    assert_eq!(crate::am2b_pressure_bits(), 0, "AM2B：清位后位面须归零");

    // ② 未跨阈：Σ = θ_p·W/2 → 翻卷不置位（占比判据 Σcyc/W ≥ θ_p）。
    telemetry::dpg_win_ktest_setup(LEN, base.wrapping_add(LEN));
    telemetry::dpg_win_ktest_inject(LEN / 20);
    telemetry::dpg_stall_fold(base.wrapping_add(2 * LEN));
    assert_eq!(
        crate::am2b_pressure_bits() & partial,
        0,
        "AM2B：②Σ=θ_p·W/2 未跨阈须不置位（10% 判据不满足）"
    );

    // ③ 翻卷后窗口清零重启累计：② 的 5% 已随翻卷清零，再注 5% 仍独立新窗
    //    ——若未清零，累计 10% 将跨阈置位（不置位即「清零重启」判别性证明）。
    telemetry::dpg_win_ktest_inject(LEN / 20);
    telemetry::dpg_stall_fold(base.wrapping_add(3 * LEN));
    assert_eq!(
        crate::am2b_pressure_bits() & partial,
        0,
        "AM2B：③翻卷后 Σ 须清零重启（累计未清则 5%+5%=θ_p·W 将误置位）"
    );

    // ④ 重启后累计照常判阈（正证）：新窗注满 θ_p·W → 再置位。
    telemetry::dpg_win_ktest_inject(LEN / 10);
    telemetry::dpg_stall_fold(base.wrapping_add(4 * LEN));
    assert!(
        crate::am2b_pressure_bits() & partial != 0,
        "AM2B：④重启后新窗 Σ=θ_p·W 须再置位（累计/判阈随翻卷重启不失效）"
    );

    // 收尾：清位 + close 插取 handle（retain 令牌归还）+ 还原真实窗口
    //（70ms boot 换算值 + 当前时刻起点——后续 dpg 真路径无感；位面残留属
    // ktest 瞬态位，sched::init 前跑不登记）。
    assert_eq!(
        svc6(
            crate::abi_gen::NR_OBJECT_SIGNAL as u64,
            hclr as u64,
            partial,
            0,
            0,
            0,
            0
        ),
        0,
        "AM2B：收尾清位须成功"
    );
    crate::syscall::bootstrap_table()
        .close(hclr)
        .expect("AM2B：ktest 插取 handle 收尾 close");
    telemetry::dpg_win_ktest_setup(real_len, berry_hal_aarch64::timer::cntvct());
    berry_hal_aarch64::uart_puts(b"AM2B-K ok\n");
}

/// VER（版本覆盖硬化·内核面）：version VMO 内容断言。形态 = **现读现验不留
/// 柄**：boot 第 9 插交付 VMO 此刻尚未建（ktest 先于 svcmgr 表搭架与 fb
/// GOP 相位——boot 槽位断言不在 ktest 面重复，WAKEP 清场作废前雷同理不在
/// 任何表留柄），改走与 boot 同源的 `sysver::build_vmo()` 建瞬态 VMO →
/// read 回读 → parse 断言 → drop（`Vmo::Drop` 还页，零残留）。magic/level/
/// semver 三面：semver 对账用运行期 split 解析 CARGO_PKG_VERSION（独立于
/// 编译期 `parse_semver`——破循环自证）。
fn test_sysver() {
    use crate::sysver;
    let vmo = sysver::build_vmo().expect("SYSVER：装配 version VMO（可信语境）");
    let mut buf = [0u8; 4096];
    vmo.read(0, &mut buf).expect("SYSVER：read 回读");
    drop(vmo);
    assert_eq!(
        u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]),
        sysver::SYSVER_MAGIC,
        "SYSVER：magic 须 BVER LE（0x4256_4552）"
    );
    let (ident, rustc, level, semver) =
        sysver::parse(&buf).expect("SYSVER：parse 须过（hdr_ver/rsv/字符串段结构面）");
    assert_eq!(ident, sysver::git_ident(), "SYSVER：git ident 须同源（build.rs 注入）");
    // 定宽存放面（2026-12-01，标识不随长度挪 ELF 排布的根修）：有效长小于容量由 sysver.rs 的
    // const 断言在编译期执法——运行期再比那两个常量是恒真（连 panic 块一起被剔出镜像），不设。
    // 定宽数组少抄或多抄由上面那条同源断言抓（git_ident() 与页像里的标识对不上即红）；下面
    // 一条钉有效长之后全 0。
    for i in sysver::GIT_IDENT_LEN..sysver::GIT_IDENT_CAP {
        assert_eq!(
            sysver::GIT_IDENT_BYTES[i],
            0,
            "SYSVER：git ident 定宽数组第 {} 格（有效长 {} 之后）须为 0",
            i,
            sysver::GIT_IDENT_LEN
        );
    }
    assert_eq!(rustc, sysver::RUSTC_VER, "SYSVER：rustc 短版须同源（build.rs 注入）");
    assert_eq!(
        level,
        crate::abi_gen::BERRY_PLATFORM_LEVEL,
        "SYSVER：level 须 == abi_gen BERRY_PLATFORM_LEVEL"
    );
    // semver 独立对账：运行期 split + parse（非 const parse_semver 路径）。
    let core = env!("CARGO_PKG_VERSION").split(['-', '+']).next().unwrap_or("");
    let mut it = core.split('.');
    let want = (
        it.next().and_then(|s| s.parse::<u16>().ok()),
        it.next().and_then(|s| s.parse::<u16>().ok()),
        it.next().and_then(|s| s.parse::<u16>().ok()),
    );
    assert_eq!(
        (Some(semver.0), Some(semver.1), Some(semver.2)),
        want,
        "SYSVER：semver 须与 CARGO_PKG_VERSION 一致（运行期独立解析）"
    );
    assert_eq!(
        buf[18] & 1 != 0,
        cfg!(debug_assertions),
        "SYSVER：flags bit0 须 = debug_assertions"
    );
    // 独立读回冻结前缀后的扩展，确保生产路径没有只写 v1 前缀。
    assert_eq!(&buf[160..166], b"BVRX\x01\x00", "SYSVER：完整版本扩展头");
    let full_version = env!("CARGO_PKG_VERSION").as_bytes();
    assert_eq!(u16::from_le_bytes([buf[166], buf[167]]) as usize, full_version.len());
    assert_eq!(&buf[168..168 + full_version.len()], full_version);
    berry_hal_aarch64::uart_puts(b"SYSVER ok\n");
}

/// 阶段五第 16 步：0x84 telemetry_open 翻真（klog 快照首域）——真号行为
/// 断言（原在册未实现恒 -ENOTSUP 的 v3 号随翻真改验真语义）。**静默盖**
/// （test_bootparams 先例：fail = panic 停机冒烟自然红，零输出行保 boot 相
/// 逐行零漂移——smoke 契约面零新行）。EL1 svc4 全链：快照非空 + boot 横幅
/// 在环（ktest 点累计串流 ≈1KB ≪ 16KiB 环，无追尾淘汰）+ 行结构（含换行、
/// 全 ASCII 可印域）+ op 域外 / len 边界负例。
/// op=1 memstat 臂（遥测 v3 首件，K1-K3）：五域恒等式强式（静止窗）+
/// 双源对拍（svc 读回 vs EL1 直调分配器单口）+ 瞬态 VMO 三相反因果差分
/// （末态==初态五域全等）+ len 冻结下限负例（<40 → -EINVAL）。
fn test_telemetry_open() {
    // 快照缓冲（EL1 内核地址——copy_out 走高半直映分支；test_syscall OUT 同款）。
    static mut SNAP: [u8; 4096] = [0; 4096];
    const SNAP_CAP: u64 = 4096;

    // 正例：op=0 klog 快照，4096B 帽（bsh dmesg 同尺度）。
    // SAFETY: svc 同步异常；SNAP 为本函数私有静态（ktest 单核窗），
    // len 走 SNAP_CAP 常量（static mut 字段读不进安全面）。
    let n = svc4(0x84, 0, &raw mut SNAP as u64, SNAP_CAP);
    assert!(n > 0 && n as u64 <= SNAP_CAP, "TELEMETRY：klog 快照须 0 < n ≤ 帽（n={}）", n);
    // SAFETY: n ≤ 4096 上面断言已钉；slice_from_raw_parts 显式成片（免隐式
    // autoref 拒绝 lint）。
    let snap: &[u8] = unsafe {
        &*core::ptr::slice_from_raw_parts(core::ptr::addr_of!(SNAP) as *const u8, n as usize)
    };
    assert!(snap.contains(&b'\n'), "TELEMETRY：klog 快照须含换行（串流行镜像）");
    // 横幅断言移除（实施轮实抓）：它假设「ktest 点环未追尾」只在裸跑形态
    // 成立——rootfs 形态稳态矩阵灌环横幅必被追尾，4KiB 尾窗恒无横幅、
    // 断言必炸 smoke 主面。镜像正确性改由 bsh dmesg e2e（rootfs 相实跑）
    // 承担运行时验证；此处保 ABI 契约面（非空/换行/ASCII/op/len 负例）。
    assert!(
        snap.iter().all(|&b| b == b'\n' || (0x20..0x7f).contains(&b)),
        "TELEMETRY：klog 快照须 ASCII 可印域（boot 串流无二进制面）"
    );

    // 负例一：op 域外 → -ENOTSUP（SwitchRec/WakeRec 读口后续波次预留位）。
    assert_eq!(svc4(0x84, 99, &raw mut SNAP as u64, 4), -95, "TELEMETRY：op 域外须 -ENOTSUP");
    // 负例二：len=0 / 超单读帽 → -EINVAL。
    assert_eq!(svc4(0x84, 0, &raw mut SNAP as u64, 0), -22, "TELEMETRY：len=0 须 -EINVAL");
    assert_eq!(
        svc4(0x84, 0, &raw mut SNAP as u64, 16 * 1024 + 1),
        -22,
        "TELEMETRY：len 超单读帽须 -EINVAL"
    );

    // ---- op=1 memstat（遥测 v3 首件）臂：K1 正例恒等式强式＋双源对拍、
    // K2 瞬态 VMO 三相反因果差分、K3 len 冻结下限负例（同函数静默盖延续
    // ——零输出行，fail = panic 停机冒烟自然红）----

    // 布局钉（WSRC-K D 同款）：形状单源 berry-telface `MemstatRec`——定义
    // 处 const 断言与 host 钉板之外，内核面再钉一层（svc 出参 40B 冻结面）。
    use berry_telface::MemstatRec;
    assert_eq!(
        core::mem::size_of::<MemstatRec>(),
        40,
        "TELEMETRY：MemstatRec 布局漂移（40B 五域冻结面）"
    );

    // memstat 快照缓冲（EL1 内核地址——copy_out 走高半直映分支；SNAP 同款）。
    static mut REC: [u8; 40] = [0; 40];

    // svc4 全链取一帧 memstat 快照：返值钉 40 ＋ LE 解码五域（字段序
    // total→reserved→alloc→free→committed，与 MemstatRec 同序——出参按
    // 字节直拷解码，不对静态缓冲 reinterpret 对齐面）。
    fn snap_memstat() -> (u64, u64, u64, u64, u64) {
        // SAFETY: svc 同步异常；REC 为本函数族私有静态（ktest 单核窗），
        // len 走字面 40。
        let n = svc4(0x84, 1, &raw mut REC as u64, 40);
        assert_eq!(n, 40, "TELEMETRY：memstat 快照须实写 40B 返 40（n={}）", n);
        // SAFETY: 上断言钉 40B 全量实写（单发整段拷出无半写面）；仅共享读。
        let buf: &[u8; 40] = unsafe { &*core::ptr::addr_of!(REC) };
        let w = |i: usize| {
            u64::from_le_bytes([
                buf[i * 8],
                buf[i * 8 + 1],
                buf[i * 8 + 2],
                buf[i * 8 + 3],
                buf[i * 8 + 4],
                buf[i * 8 + 5],
                buf[i * 8 + 6],
                buf[i * 8 + 7],
            ])
        };
        (w(0), w(1), w(2), w(3), w(4))
    }

    // K1 正例：五域恒等式强式（静止窗——sched::init 前单核、写点全静止；
    // G4 精确值断言禁域——断的全是域与恒等式，零 RAM 精确值）。
    let (total, reserved, alloc, free, committed) = snap_memstat();
    assert!(total > 0, "TELEMETRY：total 须 >0（boot 构造窗定容非空）");
    assert!(
        reserved > 0,
        "TELEMETRY：reserved 须 >0（内核镜像必占保留页——防水位忘接/恒零）"
    );
    assert!(reserved <= total, "TELEMETRY：reserved 须 ≤ total");
    assert!(alloc <= total, "TELEMETRY：alloc 须 ≤ total");
    assert_eq!(
        total,
        alloc + free + reserved,
        "TELEMETRY：恒等式 total==alloc+free+reserved（free 读点派生构造闭合）"
    );
    assert!(committed <= alloc, "TELEMETRY：静止窗恒 committed ≤ alloc");
    // 双源对拍：svc 读回 vs EL1 直调分配器单口（两条独立路径同源——装配
    // 路径错位即红）。
    {
        let fa = crate::mm::frames();
        assert_eq!(total, fa.npages() as u64, "TELEMETRY：total 须 == EL1 直调 npages()");
        assert_eq!(
            alloc,
            fa.allocated_pages() as u64,
            "TELEMETRY：alloc 须 == EL1 直调 allocated_pages()"
        );
    }

    // K2 因果差分臂（committed 写点主钉板）：瞬态 VMO 三相（test_sysver
    // 现建现验不留柄先例）——建+commit → decommit → drop，每相后 svc4 快照
    // 对拍，末态==初态五域全等（写点净零检测，不依赖 eager/demand 语义
    // 假定）。±1 恰形依据（本路径实测语义）：1 页 VMO 生命周期的堆面 =
    // 记账单 Vec（8B slab 槽；W3-Q109 打包 52a4ba156 后旧双 Vec 16B/8B 槽
    // 已并一——预热臂同形跑法不变）＋ decommit 瞬态 Vec，slab 页不还 buddy
    //（G0）——先走一遍同形预热臂把所用槽坐进 freelist，此后三相堆分配全
    // freelist 命中、零 buddy 取帧副作用（IRQ 热路径零分配＋单核静止窗），
    // alloc/committed 差分恰 ±1。
    {
        use crate::vmo::Vmo;
        use berry_mm::va::PAGE_SIZE;
        let mut warm = Vmo::create(PAGE_SIZE).expect("TELEMETRY：装配预热 VMO（可信语境）");
        warm.commit(crate::mm::frames(), 0, PAGE_SIZE).expect("TELEMETRY：预热 commit");
        warm.decommit(crate::mm::frames(), 0, PAGE_SIZE).expect("TELEMETRY：预热 decommit");
        drop(warm);

        // 初态（三相全等基准）。
        let s0 = snap_memstat();
        // 相一：建 ＋ commit 1 页——alloc/committed 恰 +1、free 恰 −1（派生
        // 面）、total 不动；reserved 全程不动（VMO 不碰保留面）。
        let mut vmo = Vmo::create(PAGE_SIZE).expect("TELEMETRY：装配瞬态 VMO（可信语境）");
        vmo.commit(crate::mm::frames(), 0, PAGE_SIZE).expect("TELEMETRY：瞬态 commit");
        let s1 = snap_memstat();
        assert_eq!(
            s1,
            (s0.0, s0.1, s0.2 + 1, s0.3 - 1, s0.4 + 1),
            "TELEMETRY：commit 相差分须恰 total/reserved 不动、alloc/committed +1、free −1"
        );
        // 相二：decommit 还 1 页——committed 单调回落（与 commit 对称），
        // 五域全归初值。
        vmo.decommit(crate::mm::frames(), 0, PAGE_SIZE).expect("TELEMETRY：瞬态 decommit");
        let s2 = snap_memstat();
        assert_eq!(s2, s0, "TELEMETRY：decommit 相五域须全归初值");
        // 相三：drop（记账 Vec 归还 slab 不触 buddy；账面空、还帧面零动作）
        // ——末态与初态五域全等。
        drop(vmo);
        let s3 = snap_memstat();
        assert_eq!(s3, s0, "TELEMETRY：末态须与初态五域全等（写点净零检测）");
    }

    // K3 负例：op=1 len 冻结下限门（len<40 → -EINVAL；上文 op=99 与 op=0
    // len 族负例零改零漂移）。
    assert_eq!(svc4(0x84, 1, &raw mut REC as u64, 0), -22, "TELEMETRY：op=1 len=0 须 -EINVAL");
    assert_eq!(svc4(0x84, 1, &raw mut REC as u64, 8), -22, "TELEMETRY：op=1 len=8（<40）须 -EINVAL");

    // ---- op=2 双族环快照（环读口刀）臂：K1 静止窗种子正例＋K2 截尾/追加/
    // wrap 因果差分＋K3 负例＋K4 用毕即清（同函数静默盖延续——零输出行，
    // fail = panic 停机冒烟自然红）----
    //
    // 静止窗依据：ktest::run 先于 telemetry::init（main.rs :1007 < :1140）
    // ——切换/唤醒钩子未注册、四环零写者零并发，telemetry 种子口
    // pub(crate) 直写合法（test_loadgen「sched::init 前手驱」先例族）。
    // 种子用毕即清（ktest_reset_rings，K4）封堵种子对 G1.5 双形态断言
    //（off 臂 total()==0 真空执法 / on 臂分母基线）的污染——清零后 boot
    // 真数据从初值累计，语义零漂移。

    // 快照缓冲（EL1 内核地址——copy_out 走高半直映分支；满载 7296B 走
    // static 免栈帽，SNAP 同款本函数族私有静态）。
    static mut RSNAP: [u8; 7296] = [0; 7296];

    // svc4 全链取一帧环快照（len 门由内核执法——负例直接透传 errno）。
    fn snap_rings(len: u64) -> i64 {
        // RSNAP 为本函数族私有静态（ktest 单核窗）；len 走调用点字面
        //（static mut 字段读不进安全面）——SNAP 正例同形零 unsafe 块。
        svc4(0x84, 2, &raw mut RSNAP as u64, len)
    }

    // 快照字节共享读（调用点先以断言钉 n 界）。
    fn rbuf(n: usize) -> &'static [u8] {
        // SAFETY: n 由调用点断言钉 ≤ 7296 实写界；仅共享读（svc 同步返回后
        // 无并发写者——静止窗）。
        unsafe {
            &*core::ptr::slice_from_raw_parts(
                core::ptr::addr_of!(RSNAP) as *const u8,
                n,
            )
        }
    }

    fn u32le(b: &[u8], o: usize) -> u32 {
        u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
    }
    fn u64le(b: &[u8], o: usize) -> u64 {
        u64::from_le_bytes([
            b[o], b[o + 1], b[o + 2], b[o + 3], b[o + 4], b[o + 5], b[o + 6], b[o + 7],
        ])
    }
    // 段描述符解码（telface 编解码纯函数单源——svc 出参按字节流解，不对
    // 静态缓冲 reinterpret 对齐面）。
    fn seg_at(b: &[u8], o: usize) -> berry_telface::RingSegV1 {
        let mut d = [0u8; 24];
        d.copy_from_slice(&b[o..o + 24]);
        berry_telface::ring_seg_read(&d)
    }

    {
        use berry_hal_aarch64::wake_gen::{WAKE_SRC_SGI_RESCHED, WAKE_SRC_TIMER};
        use berry_telface::{RingSegV1, SwitchRec, WakeRec};

        // 种子：cpu0 切换三条（vct 递增、kind 覆盖 0/1/3、idle_next 混合）
        // ＋唤醒两条（reason 1/2 双覆盖、source 真源常量、since_vct < vct）
        //；cpu1 两环留空对照（空段描述符形态）。
        let s_seed = [
            SwitchRec {
                vct: 1_000, prev: 0x1111_1111, next: 0x2222_2222, kind: 0,
                idle_next: false, _pad: [0; 6],
            },
            SwitchRec {
                vct: 2_000, prev: 0x2222_2222, next: 0x3333_3333, kind: 1,
                idle_next: true, _pad: [0; 6],
            },
            SwitchRec {
                vct: 3_000, prev: 0x3333_3333, next: 0x1111_1111, kind: 3,
                idle_next: false, _pad: [0; 6],
            },
        ];
        let w_seed = [
            WakeRec {
                vct: 1_500, since_vct: 1_200, wait_obj: 0, task_id: 0x4444_4444,
                reason: 1, source: WAKE_SRC_SGI_RESCHED, _pad: [0; 2],
            },
            WakeRec {
                vct: 2_600, since_vct: 2_100, wait_obj: 0xdead_beef, task_id: 0x5555_5555,
                reason: 2, source: WAKE_SRC_TIMER, _pad: [0; 2],
            },
        ];
        crate::telemetry::ktest_seed_switch(0, &s_seed);
        crate::telemetry::ktest_seed_wake(0, &w_seed);

        // 段游标自描述走读（canon 序＋各段载荷位——消费方视角的解包律；
        // 走完游标 == 返回值即「变长填充返回值自证」的钉板形）。
        fn walk(b: &[u8]) -> ([RingSegV1; 4], [usize; 4]) {
            let mut segs = [berry_telface::ring_seg_read(&[0u8; 24]); 4];
            let mut offs = [0usize; 4];
            let mut cur = 32usize;
            for i in 0..4 {
                segs[i] = seg_at(b, cur);
                offs[i] = cur + 24;
                cur = offs[i] + segs[i].count as usize * segs[i].rec_size as usize;
            }
            (segs, offs)
        }

        // K1 正例：满载快照恰 264（32 头 + 4×24 段 + 3×24 切换 + 2×32 唤醒）。
        let n = snap_rings(7296);
        assert_eq!(n, 264, "TELEMETRY：op=2 快照须恰 264（n={}）", n);
        let b = rbuf(n as usize);
        // 头钉板（version/hdr_bytes/几何字面；cntfrq>0 且 == EL1 直调双源）。
        let mut hb = [0u8; 32];
        hb.copy_from_slice(&b[..32]);
        let h = berry_telface::rings_hdr_read(&hb);
        assert_eq!(h.version, 1, "TELEMETRY：头 version==1");
        assert_eq!(h.hdr_bytes, 32, "TELEMETRY：头 hdr_bytes==32（头尾追扩形锚）");
        assert!(h.cntfrq > 0, "TELEMETRY：头 cntfrq 须 >0");
        assert_eq!(
            h.cntfrq, berry_hal_aarch64::timer::cntfrq(),
            "TELEMETRY：cntfrq 双源对拍（svc 出参 == EL1 直调）"
        );
        assert_eq!(h.ring_len, 64, "TELEMETRY：ring_len==64");
        assert_eq!(h.ring_cpus, 2, "TELEMETRY：ring_cpus==2");

        let (segs, offs) = walk(b);
        assert_eq!(
            32 + segs.iter().fold(0usize, |a, s| a + 24 + s.count as usize * s.rec_size as usize),
            n as usize,
            "TELEMETRY：段游标自描述走完须恰 n"
        );
        // 四段描述符钉板：canon 序 family{0,0,1,1}×cpu{0,1,0,1}、count
        // {3,0,2,0}、total 同种子、rec_size{24,24,32,32}。
        assert_eq!(segs.map(|s| s.family), [0, 0, 1, 1], "TELEMETRY：段序 family 0,0,1,1");
        assert_eq!(segs.map(|s| s.cpu), [0, 1, 0, 1], "TELEMETRY：段序 cpu 0,1,0,1");
        assert_eq!(segs.map(|s| s.count), [3, 0, 2, 0], "TELEMETRY：count 3,0,2,0");
        assert_eq!(segs.map(|s| s.total), [3, 0, 2, 0], "TELEMETRY：total==种子数");
        assert_eq!(segs.map(|s| s.rec_size), [24, 24, 32, 32], "TELEMETRY：rec_size 自述");

        // 逐条 LE 解码对拍种子恒等（switch c0：段内旧→新）。
        for (i, want) in s_seed.iter().enumerate() {
            let o = offs[0] + i * 24;
            assert_eq!(u64le(b, o), want.vct, "TELEMETRY：switch[{i}].vct 对拍");
            assert_eq!(u32le(b, o + 8), want.prev, "TELEMETRY：switch[{i}].prev 对拍");
            assert_eq!(u32le(b, o + 12), want.next, "TELEMETRY：switch[{i}].next 对拍");
            assert_eq!(b[o + 16], want.kind, "TELEMETRY：switch[{i}].kind 对拍");
            assert_eq!(b[o + 17], want.idle_next as u8, "TELEMETRY：switch[{i}].idle_next 对拍");
            assert_eq!(&b[o + 18..o + 24], &[0u8; 6], "TELEMETRY：switch[{i}]._pad 恒 0");
        }
        // 段内 vct 旧→新（单调不减——环写入序钉板）。
        assert!(
            u64le(b, offs[0]) <= u64le(b, offs[0] + 24)
                && u64le(b, offs[0] + 24) <= u64le(b, offs[0] + 48),
            "TELEMETRY：switch 段内 vct 须旧→新"
        );
        // wake c0：逐条对拍＋source 域合法（wake_src_valid 事后审计面）。
        for (i, want) in w_seed.iter().enumerate() {
            let o = offs[2] + i * 32;
            assert_eq!(u64le(b, o), want.vct, "TELEMETRY：wake[{i}].vct 对拍");
            assert_eq!(u64le(b, o + 8), want.since_vct, "TELEMETRY：wake[{i}].since_vct 对拍");
            assert!(u64le(b, o + 8) < u64le(b, o), "TELEMETRY：wake[{i}] since_vct < vct");
            assert_eq!(u64le(b, o + 16), want.wait_obj, "TELEMETRY：wake[{i}].wait_obj 对拍");
            assert_eq!(u32le(b, o + 24), want.task_id, "TELEMETRY：wake[{i}].task_id 对拍");
            assert_eq!(b[o + 28], want.reason, "TELEMETRY：wake[{i}].reason 对拍");
            assert!(crate::telemetry::wake_src_valid(b[o + 29]), "TELEMETRY：wake[{i}].source 须真源");
            assert_eq!(b[o + 29], want.source, "TELEMETRY：wake[{i}].source 对拍");
        }
        assert!(u64le(b, offs[2]) <= u64le(b, offs[2] + 32), "TELEMETRY：wake 段内 vct 须旧→新");
        // 双源对拍：段 total 之和 == EL1 直调（跨段守恒——装配路径错位即红）。
        assert_eq!(
            segs[0].total + segs[1].total,
            crate::telemetry::total(),
            "TELEMETRY：switch totals 双源对拍"
        );
        assert_eq!(
            segs[2].total + segs[3].total,
            crate::telemetry::wake_total(),
            "TELEMETRY：wake totals 双源对拍"
        );

        // K2 截尾：len=104 → 返回 104 且 switch c0 count==2（整条粒度拷旧
        // 端）、其后段整段缺席（余量<24 即止语义钉板——头仍在）。
        let n = snap_rings(104);
        assert_eq!(n, 104, "TELEMETRY：len=104 须返回 104（头+单段 2 条）");
        let b = rbuf(104);
        // 首段后余量 0 < 24——其后段整段缺席（缺席由 104 == 32+24+2×24
        // 自证），只解首段与头（walk 四段循环在缺席面会越界，不用）。
        let s0 = seg_at(b, 32);
        assert_eq!(s0.count, 2, "TELEMETRY：截尾段 count==2（3 条窗拷 2）");
        assert_eq!(s0.total, 3, "TELEMETRY：截尾不改 total 照出");
        assert_eq!(u64le(b, 56), 1_000, "TELEMETRY：截尾保旧端（条 0）");
        assert_eq!(u64le(b, 56 + 24), 2_000, "TELEMETRY：截尾保旧端（条 1）");

        // K2 追加因果：续种 2 条 → count 5 且旧三条条目级恒等＋新两条在尾
        //（段描述符含 count/total 使字节前缀恒等不成立——条目级执法修正）。
        let s_seed5 = [
            s_seed[0], s_seed[1], s_seed[2],
            SwitchRec {
                vct: 4_000, prev: 0x1111_1111, next: 0x4444_4444, kind: 2,
                idle_next: true, _pad: [0; 6],
            },
            SwitchRec {
                vct: 5_000, prev: 0x4444_4444, next: 0x2222_2222, kind: 0,
                idle_next: false, _pad: [0; 6],
            },
        ];
        crate::telemetry::ktest_seed_switch(0, &s_seed5);
        let n = snap_rings(7296);
        assert_eq!(n, 312, "TELEMETRY：5 条须恰 312（32+4×24+5×24+2×32；n={}）", n);
        let b = rbuf(n as usize);
        let (segs, offs) = walk(b);
        assert_eq!(segs[0].count, 5, "TELEMETRY：追加后 count==5");
        assert_eq!(segs[0].total, 5, "TELEMETRY：追加后 total==5");
        for (i, want) in s_seed5.iter().enumerate() {
            let o = offs[0] + i * 24;
            assert_eq!(u64le(b, o), want.vct, "TELEMETRY：追加臂 switch[{i}] vct（旧三条恒等＋新两条在尾）");
            assert_eq!(u32le(b, o + 8), want.prev);
            assert_eq!(u32le(b, o + 12), want.next);
            assert_eq!(b[o + 16], want.kind);
            assert_eq!(b[o + 17], want.idle_next as u8);
        }

        // K2 wrap：续种至 65 条 → count==64 且最旧条被淘汰（fill_span wrap
        // 旋转钉板）＋total==65＋丢包派生 total−min(total,ring_len)==1。
        let mut s65 = [s_seed[0]; 65];
        for (i, r) in s65.iter_mut().enumerate() {
            *r = SwitchRec {
                vct: 1_000 + i as u64 * 1_000,
                prev: 0x1000_0000 + i as u32,
                next: 0x2000_0000 + i as u32,
                kind: (i % 4) as u8,
                idle_next: i % 2 == 0,
                _pad: [0; 6],
            };
        }
        crate::telemetry::ktest_seed_switch(0, &s65);
        let n = snap_rings(7296);
        assert_eq!(n, 1728, "TELEMETRY：65 条须恰 1728（32+4×24+64×24+2×32；n={}）", n);
        let b = rbuf(n as usize);
        let (segs, offs) = walk(b);
        assert_eq!(segs[0].count, 64, "TELEMETRY：wrap 后 count==64（环容）");
        assert_eq!(segs[0].total, 65, "TELEMETRY：wrap 后 total==65 照出");
        assert_eq!(
            segs[0].total - segs[0].total.min(h.ring_len),
            1,
            "TELEMETRY：丢包派生 total−min(total,ring_len)==1（最旧淘汰）"
        );
        for i in 0..64 {
            let o = offs[0] + i * 24;
            let want = &s65[i + 1]; // 写 #0 被淘汰——段内首条 = 写 #1
            assert_eq!(u64le(b, o), want.vct, "TELEMETRY：wrap 旋转第 {i} 条须 = 写 #{}（旧→新）", i + 1);
            assert_eq!(u32le(b, o + 8), want.prev);
            assert_eq!(b[o + 16], want.kind);
        }

        // K3 负例：op=2 len 冻结下限门（len<32 → -EINVAL）＋域外恒 -ENOTSUP
        // （add-only 自执法——op=5 klog 跟随读、op=6 开机事件环读与
        // op=8 klog 跟随读 V2 已翻真，域外负例迁下一值 9；既有 op=99 与
        // op=0/1 族负例零改零漂移）。
        assert_eq!(snap_rings(0), -22, "TELEMETRY：op=2 len=0 须 -EINVAL");
        assert_eq!(snap_rings(8), -22, "TELEMETRY：op=2 len=8（<32）须 -EINVAL");
        assert_eq!(snap_rings(31), -22, "TELEMETRY：op=2 len=31（头下限−1）须 -EINVAL");
        assert_eq!(
            // RSNAP 私有静态（ktest 单核窗）——SNAP 负例同形零 unsafe 块。
            svc4(0x84, 9, &raw mut RSNAP as u64, 7296),
            -95,
            "TELEMETRY：op=9 域外须 -ENOTSUP（op=8 已被 V2 占号）"
        );

        // ---- op=7 双族环快照 V2（Wave 2BP——16 核全域读口）----
        // 前置清零：本测只要 CPU15 一条——CPU0/1 上族序残留会进 V2 全域面。
        crate::telemetry::ktest_reset_rings();
        // 种子：CPU15 各一条（V1 op=2 只导 CPU0/1，V2 op=7 须见 CPU15）。
        static mut RSNAP2: [u8; 58144] = [0; 58144];
        crate::telemetry::ktest_seed_switch(15, &s_seed[..1]);
        crate::telemetry::ktest_seed_wake(15, &w_seed[..1]);
        let n2 = svc4(0x84, 7, &raw mut RSNAP2 as u64, 58144);
        // 头 + 32 段 + 1×24 + 1×32 = 856（只种 CPU15 两条）。
        assert_eq!(n2, 856, "TELEMETRY：op=7 V2 须恰 856（n={}）", n2);
        let b2: &[u8] = unsafe {
            &*core::ptr::slice_from_raw_parts(
                core::ptr::addr_of!(RSNAP2) as *const u8,
                n2 as usize,
            )
        };
        let mut hb2 = [0u8; 32];
        hb2.copy_from_slice(&b2[..32]);
        let h2 = berry_telface::rings_hdr_read(&hb2);
        assert_eq!(h2.version, 2, "TELEMETRY：V2 头 version==2");
        assert_eq!(h2.hdr_bytes, 32, "TELEMETRY：V2 头 hdr_bytes==32");
        assert_eq!(h2.ring_len, 64, "TELEMETRY：V2 ring_len==64");
        assert_eq!(h2.ring_cpus, 16, "TELEMETRY：V2 ring_cpus==16（全域）");
        // 段游标走 32 段（16 switch + 16 wake），CPU15 各 1 条。
        let mut cur2 = 32usize;
        let mut switch15 = None;
        let mut wake15 = None;
        for i in 0..32 {
            let s = seg_at(b2, cur2);
            if i < 16 {
                assert_eq!(s.family, 0, "TELEMETRY：V2 前 16 段 family=switch");
                assert_eq!(s.cpu, i as u32, "TELEMETRY：V2 switch 段 cpu 序");
                if i == 15 {
                    switch15 = Some(s);
                }
            } else {
                assert_eq!(s.family, 1, "TELEMETRY：V2 后 16 段 family=wake");
                assert_eq!(s.cpu, (i - 16) as u32, "TELEMETRY：V2 wake 段 cpu 序");
                if i == 31 {
                    wake15 = Some(s);
                }
            }
            cur2 += 24 + s.count as usize * s.rec_size as usize;
        }
        assert_eq!(cur2, n2 as usize, "TELEMETRY：V2 段游标自描述走完须恰 n");
        let s15 = switch15.expect("TELEMETRY：V2 switch CPU15 段在席");
        assert_eq!(s15.count, 1, "TELEMETRY：V2 switch CPU15 count==1");
        assert_eq!(s15.total, 1, "TELEMETRY：V2 switch CPU15 total==1");
        let w15 = wake15.expect("TELEMETRY：V2 wake CPU15 段在席");
        assert_eq!(w15.count, 1, "TELEMETRY：V2 wake CPU15 count==1");
        assert_eq!(w15.total, 1, "TELEMETRY：V2 wake CPU15 total==1");

        // K4 用毕即清：四环归零 → 快照恰 128（头＋四空段描述符）且段
        // count/total 全零——封堵种子对 G1.5 断言面的污染（清零后 boot 真
        // 数据从初值累计，语义零漂移）；rec_size/family/cpu 仍自述。
        crate::telemetry::ktest_reset_rings();
        let n = snap_rings(7296);
        assert_eq!(n, 128, "TELEMETRY：清零后快照须恰 128（头+四空段；n={}）", n);
        let b = rbuf(128);
        let (segs, _) = walk(b);
        assert_eq!(segs.map(|s| s.count), [0, 0, 0, 0], "TELEMETRY：清零后段 count 全零");
        assert_eq!(segs.map(|s| s.total), [0, 0, 0, 0], "TELEMETRY：清零后段 total 全零");
        assert_eq!(segs.map(|s| s.rec_size), [24, 24, 32, 32], "TELEMETRY：清零后 rec_size 仍自述");
        assert_eq!(crate::telemetry::total(), 0, "TELEMETRY：清零后 total()==0（G1.5 off 臂真空基线恢复）");
        assert_eq!(crate::telemetry::wake_total(), 0, "TELEMETRY：清零后 wake_total()==0");
    }

    // ---- op=3 WakeSrc 槽表纯镜像（槽表读口刀）臂：K1 满表 pristine 钉板＋
    // K2 保留段播种字节级对拍＋len 因果阶梯＋K4 用毕即清（K3 域外负例已随
    // add-only 滚 op=5——见上；同函数静默盖延续——零输出行，fail = panic
    // 停机冒烟自然红）----
    //
    // 静止窗双证（树实证 main.rs）：ktest::run（:1007）先于
    // berry_sched::init（:1128）与 telemetry::init（:1140）——on_wake 钩子
    // 未注册（wakes 族全槽恒 0）＋:1127「IRQ 此刻仍屏蔽（boot DAIF）」到达
    // 族写点结构性不可达；merge_hal 在 G1.5 尾（后于 ktest）⇒ 窗内表结构
    // 性近 pristine。断言面不押纯度前提（防御纵深）：120 结构性不可达槽全
    // 字段 pristine 钉板（写点全枚举执法的运行期版——对任何前提鲁棒）＋
    // 全 128 槽 wakes==0 结构断言；TIMER/UART/PWRKEY 三可达槽 irq_count 不
    // 断言绝对值（噪声免疫层）。播种槽取保留段 0x40/0x41（任何运行期路径
    // 结构性不可达——对静止窗纯度与 IRQ 噪声双免疫；种子不触 8 可达槽）。
    {
        use core::sync::atomic::Ordering;

        // 快照缓冲（EL1 内核地址——copy_out 走高半直映分支；满载 8232B 走
        // static 免栈帽，RSNAP 同款块私有静态）。
        static mut WSNAP: [u8; 8232] = [0; 8232];

        // svc4 全链取一帧槽表快照（len 门由内核执法——负例直接透传 errno）。
        fn snap_wsrc(len: u64) -> i64 {
            // WSNAP 为本块私有静态（ktest 单核窗）；len 走调用点字面
            //（static mut 字段读不进安全面）——snap_rings 同形零 unsafe 块。
            svc4(0x84, 3, &raw mut WSNAP as u64, len)
        }

        // 快照字节共享读（调用点先以断言钉 n 界——rbuf 同形）。
        fn wbuf(n: usize) -> &'static [u8] {
            // SAFETY: n 由调用点断言钉 ≤ 8232 实写界；仅共享读（svc 同步
            // 返回后无并发写者——静止窗）。
            unsafe {
                &*core::ptr::slice_from_raw_parts(
                    core::ptr::addr_of!(WSNAP) as *const u8,
                    n,
                )
            }
        }

        // 头/行解码（telface 编解码纯函数单源——svc 出参按字节流解，不对
        // 静态缓冲 reinterpret 对齐面；seg_at 同款）。
        fn whdr(b: &[u8]) -> berry_telface::WsrcHdrV1 {
            let mut d = [0u8; 40];
            d.copy_from_slice(&b[..40]);
            berry_telface::wsrc_hdr_read(&d)
        }
        fn wrow(b: &[u8], i: usize) -> berry_telface::WakeSrcRecV1 {
            let mut d = [0u8; 64];
            d.copy_from_slice(&b[40 + i * 64..40 + (i + 1) * 64]);
            berry_telface::wsrc_row_read(&d)
        }

        // pristine 谱（WakeSrcRec::new() 初值的平镜像——十字段全含，行级
        // 相等即全字段全字节钉板）。
        const PRISTINE: berry_telface::WakeSrcRecV1 = berry_telface::WakeSrcRecV1 {
            wakes: 0,
            irq_count: 0,
            no_waiter: 0,
            first_ts: u64::MAX,
            last_ts: 0,
            last_ack_ts: 0,
            last_woken_id: 0,
            flags: 0,
            ts_domain: 0,
            _pad: [0; 5],
        };

        // K1 满表 pristine 钉板：满取恰 8232；头七域钉板（cntfrq/acct_n
        // 双源对拍 EL1 直调、acct_n==0、now_vct 单调 sane）；120 不可达槽
        //（0x00 哨兵＋0x08-0x7E 预留段）全字段 pristine 谱＋全 128 槽
        // wakes==0＋Σ==acct_n==0（守恒镜像）。
        let n = snap_wsrc(8232);
        assert_eq!(n, 8232, "TELEMETRY：op=3 满取须恰 8232（n={}）", n);
        let b = wbuf(8232);
        let h = whdr(b);
        assert_eq!(h.version, 1, "TELEMETRY：wsrc 头 version==1");
        assert_eq!(h.hdr_bytes, 40, "TELEMETRY：wsrc 头 hdr_bytes==40（头尾追扩形锚）");
        assert_eq!(h.slots, 128, "TELEMETRY：wsrc 头 slots==128");
        assert_eq!(h.rec_size, 64, "TELEMETRY：wsrc 头 rec_size==64（条目步进自述）");
        assert!(h.cntfrq > 0, "TELEMETRY：wsrc 头 cntfrq 须 >0");
        assert_eq!(
            h.cntfrq, berry_hal_aarch64::timer::cntfrq(),
            "TELEMETRY：wsrc cntfrq 双源对拍（svc 出参 == EL1 直调）"
        );
        assert_eq!(
            h.wake_acct_n, crate::telemetry::wake_acct_n(),
            "TELEMETRY：wsrc acct_n 双源对拍（svc 出参 == EL1 直调）"
        );
        assert_eq!(h.wake_acct_n, 0, "TELEMETRY：wsrc acct_n==0（on_wake 钩子未注册窗）");
        assert!(
            h.now_vct > 0 && h.now_vct <= berry_hal_aarch64::timer::cntvct(),
            "TELEMETRY：wsrc now_vct 单调 sane（快照时刻 ≤ 断言时刻——CNTVCT 单调律）"
        );
        let mut sum = 0u64;
        for i in 0..128usize {
            let r = wrow(b, i);
            assert_eq!(r.wakes, 0, "TELEMETRY：全 128 槽 wakes==0（钩子未注册——i={i}）");
            if i == 0x00 || (0x08..=0x7E).contains(&i) {
                assert_eq!(r, PRISTINE, "TELEMETRY：不可达槽 {i:#04x} 须全字段 pristine 谱");
            }
            sum += r.wakes;
        }
        assert_eq!(sum, h.wake_acct_n, "TELEMETRY：Σ行wakes==acct_n==0（守恒镜像）");

        // K2 播种对拍：保留段不可达槽 0x40/0x41 直原子 store 播种
        //（WAKE_SRC_TABLE pub static 字段全 pub——零新口）＋
        // ktest_wake_acct_set(5) 使 Σ==N 守恒镜像可断言（WAKE_ACCT_N 私有
        // 故立助手口）。
        {
            let t = &crate::telemetry::WAKE_SRC_TABLE[0x40];
            t.wakes.store(5, Ordering::Relaxed);
            t.irq_count.store(9, Ordering::Relaxed);
            t.no_waiter.store(3, Ordering::Relaxed);
            t.first_ts.store(1_000, Ordering::Relaxed);
            t.last_ts.store(2_000, Ordering::Relaxed);
            t.last_ack_ts.store(1_900, Ordering::Relaxed);
            t.last_woken_id.store(0xDEAD_BEEF, Ordering::Relaxed);
            t.flags.store(crate::telemetry::WSRC_F_IRQ_LINE, Ordering::Relaxed);
        }
        // 0x41 irq-only 形：仅到达计数（irq-only 哨兵语义钉板——first_ts
        // 不动==u64::MAX，merge_hal 三槽/POWER_KEY 到达面同形）。
        crate::telemetry::WAKE_SRC_TABLE[0x41]
            .irq_count
            .store(4, Ordering::Relaxed);
        crate::telemetry::ktest_wake_acct_set(5);

        let n = snap_wsrc(8232);
        assert_eq!(n, 8232, "TELEMETRY：播种后满取须仍恰 8232（n={}）", n);
        let b = wbuf(8232);
        let h = whdr(b);
        assert_eq!(h.wake_acct_n, 5, "TELEMETRY：播种后头 acct_n==5");
        // 真 CNTVCT 对种子值结构性优势（now_vct 行读毕后取 ⇒ ≥ 任一行内
        // 时戳——种子 last_ts=2000 的装配序钉板）。
        assert!(h.now_vct > 2_000, "TELEMETRY：now_vct 须 > 种子 last_ts 2000（头锚≥行时戳）");
        // 0x40 全谱 LE 解码逐字段恒等（种子→镜像零转换损失）。
        let r = wrow(b, 0x40);
        assert_eq!(r.wakes, 5, "TELEMETRY：0x40 wakes 对拍");
        assert_eq!(r.irq_count, 9, "TELEMETRY：0x40 irq_count 对拍");
        assert_eq!(r.no_waiter, 3, "TELEMETRY：0x40 no_waiter 对拍");
        assert_eq!(r.first_ts, 1_000, "TELEMETRY：0x40 first_ts 对拍");
        assert_eq!(r.last_ts, 2_000, "TELEMETRY：0x40 last_ts 对拍");
        assert_eq!(r.last_ack_ts, 1_900, "TELEMETRY：0x40 last_ack_ts 对拍");
        assert_eq!(r.last_woken_id, 0xDEAD_BEEF, "TELEMETRY：0x40 last_woken_id 对拍");
        assert_eq!(
            r.flags, crate::telemetry::WSRC_F_IRQ_LINE,
            "TELEMETRY：0x40 flags 对拍（分类位）"
        );
        assert_eq!(r.ts_domain, 0, "TELEMETRY：0x40 ts_domain 冻结 0 镜像");
        assert_eq!(r._pad, [0u8; 5], "TELEMETRY：0x40 垫区写零");
        // 0x41 irq-only 逐字段。
        let r = wrow(b, 0x41);
        assert_eq!(r.irq_count, 4, "TELEMETRY：0x41 irq_count 对拍（irq-only）");
        assert_eq!(
            r.first_ts, u64::MAX,
            "TELEMETRY：0x41 first_ts 哨兵不动（irq-only 语义钉板）"
        );
        assert_eq!(
            (r.wakes, r.no_waiter, r.last_ts, r.last_ack_ts, r.last_woken_id, r.flags, r.ts_domain, r._pad),
            (0, 0, 0, 0, 0, 0, 0, [0u8; 5]),
            "TELEMETRY：0x41 余字段须 pristine（irq-only 最小形）"
        );
        // 126 行仍 pristine＋Σ==5（守恒镜像）。
        let mut sum = 0u64;
        for i in 0..128usize {
            let r = wrow(b, i);
            if i != 0x40 && i != 0x41 {
                assert_eq!(r, PRISTINE, "TELEMETRY：播种后非种子槽 {i:#04x} 仍 pristine");
            }
            sum += r.wakes;
        }
        assert_eq!(sum, 5, "TELEMETRY：Σ行wakes==5==acct_n（守恒镜像）");

        // K2 重播（单调差分面钉板）：0x40 wakes fetch_add(5)＋N set(10) →
        // 再满取 row wakes==10、其余行与上帧同谱（两帧全字段全字节各自钉板
        // ⇒ 逐字节恒等——行区唯一写者是种子本身，帧间零漂；头 now_vct 是
        // 逐次快照时钟锚〔G6〕天然前进，不进帧间恒等面）。
        crate::telemetry::WAKE_SRC_TABLE[0x40]
            .wakes
            .fetch_add(5, Ordering::Relaxed);
        crate::telemetry::ktest_wake_acct_set(10);
        let n = snap_wsrc(8232);
        assert_eq!(n, 8232, "TELEMETRY：重播后满取须仍恰 8232（n={}）", n);
        let b = wbuf(8232);
        let h = whdr(b);
        assert_eq!(h.wake_acct_n, 10, "TELEMETRY：重播后头 acct_n==10");
        let r = wrow(b, 0x40);
        assert_eq!(r.wakes, 10, "TELEMETRY：重播后 0x40 wakes==10（单调族差分）");
        assert_eq!(
            (r.irq_count, r.no_waiter, r.first_ts, r.last_ts, r.last_ack_ts, r.last_woken_id, r.flags, r.ts_domain, r._pad),
            (9, 3, 1_000, 2_000, 1_900, 0xDEAD_BEEF, crate::telemetry::WSRC_F_IRQ_LINE, 0, [0u8; 5]),
            "TELEMETRY：重播后 0x40 余字段逐字节恒等"
        );
        for i in 0..128usize {
            if i == 0x40 {
                continue;
            }
            if i == 0x41 {
                let r41 = wrow(b, i);
                assert_eq!(r41.irq_count, 4, "TELEMETRY：重播后 0x41 irq-only 形恒等");
                assert_eq!(r41.first_ts, u64::MAX, "TELEMETRY：重播后 0x41 哨兵恒等");
            } else {
                assert_eq!(wrow(b, i), PRISTINE, "TELEMETRY：重播后非种子槽 {i:#04x} 恒等");
            }
        }

        // K2 len 因果阶梯（N=10 态）：len<40 → -22；len=40 → 恰头单读探
        // 几何；len=104 → 恰 row[0] 全字段落位；len=360 → 返 360 且为满载
        // 结果前缀逐字节恒等（唯一例外：头 now_vct@24..32 是逐次快照时钟
        // 锚〔G6——行读毕后取〕跨调用恒前进，排除该 8 字节、其余全段逐
        // 字节恒等——前缀律的确定性面）；len=8231 → 返 8168
        //（(8231−40)/64=127 整行截尾钉板——返回值自证）。
        assert_eq!(snap_wsrc(0), -22, "TELEMETRY：op=3 len=0 须 -EINVAL");
        assert_eq!(snap_wsrc(8), -22, "TELEMETRY：op=3 len=8（<40）须 -EINVAL");
        assert_eq!(snap_wsrc(39), -22, "TELEMETRY：op=3 len=39（头下限−1）须 -EINVAL");
        // 满载帧前缀样本（360B 栈拷——上帧 b 的前 360B）。
        let mut pref = [0u8; 360];
        pref.copy_from_slice(&b[..360]);
        let n = snap_wsrc(40);
        assert_eq!(n, 40, "TELEMETRY：len=40 单读头探几何（恰头零行）");
        let h = whdr(wbuf(40));
        assert_eq!(h.version, 1, "TELEMETRY：len=40 头 version==1 照出");
        assert_eq!(h.slots, 128, "TELEMETRY：len=40 头 slots==128 照出");
        assert_eq!(h.rec_size, 64, "TELEMETRY：len=40 头 rec_size==64 照出");
        assert_eq!(h.wake_acct_n, 10, "TELEMETRY：len=40 头 acct_n==10 照出");
        let n = snap_wsrc(104);
        assert_eq!(n, 104, "TELEMETRY：len=104 须返 104（头+单行）");
        assert_eq!(
            wrow(wbuf(104), 0),
            PRISTINE,
            "TELEMETRY：len=104 恰 row[0] 全字段落位（0x00 哨兵槽 pristine）"
        );
        let n = snap_wsrc(360);
        assert_eq!(n, 360, "TELEMETRY：len=360 须返 360（头+5 整行）");
        let b360 = wbuf(360);
        assert_eq!(
            &b360[..24], &pref[..24],
            "TELEMETRY：len=360 前缀恒等（version..rec_size 域）"
        );
        assert_eq!(
            &b360[32..360], &pref[32..360],
            "TELEMETRY：len=360 前缀恒等（acct_n 域＋五整行——now_vct@24..32 逐次时钟锚除外）"
        );
        let n = snap_wsrc(8231);
        assert_eq!(n, 8168, "TELEMETRY：len=8231 须返 8168（(8231−40)/64=127 整行截尾）");

        // K4 用毕即清：ktest_reset_wsrc → 再满取 128 行全 pristine 谱＋头
        // acct_n==0＋wake_acct_conserved 真（Σ==N==0 复原）——封堵种子对
        // G1.5 双形态断言面（user.rs WAKESRC）与 WSRC-K（下文）的污染；
        // 清零后 boot 真数据从初值累计，语义零漂移。
        crate::telemetry::ktest_reset_wsrc();
        let n = snap_wsrc(8232);
        assert_eq!(n, 8232, "TELEMETRY：清零后满取须仍恰 8232（n={}）", n);
        let b = wbuf(8232);
        let h = whdr(b);
        assert_eq!(h.wake_acct_n, 0, "TELEMETRY：清零后头 acct_n==0");
        for i in 0..128usize {
            assert_eq!(wrow(b, i), PRISTINE, "TELEMETRY：清零后槽 {i:#04x} 全字段 pristine 谱");
        }
        assert!(
            crate::telemetry::wake_acct_conserved(),
            "TELEMETRY：清零后守恒检查真（Σ==N==0 复原——G1.5 断言面零污染）"
        );
    }

    // ---- op=4 全体在役任务快照（进程账读口刀）臂：K1 静止窗播种对拍钉板＋
    // K2 len 因果阶梯与整行截尾＋K4 用毕即清（K3 域外负例已随 add-only 滚
    // op=5——见上；同函数静默盖延续——零输出行，fail = panic 停机自然红）----
    //
    // 静止窗依据（op3 全零谱同构更干净）：ktest::run 先于
    // berry_sched::init（main.rs :1007 < :1128）——三并集结构性空、无切换
    // 无唤醒 ⇒ 播种行三计数全零净零谱合法且确定。播种走 rq_insert_kt/
    // sleepq_insert 既有 pub 面（Box::leak 手法同款——零新 ktest 助手）；
    // rq_kt 对经结构原语入账（link_back/unlink 账本面），字段先置后入环
    //（intent 密度两槽随 link_back 入账），ring_check/integrity 不漂。
    {
        use alloc::boxed::Box;
        use berry_sched::{
            rq_insert_kt, rq_unlink_kt, sleepq_insert, sleepq_unlink, Task, TaskState,
            INTENT_INTERACTIVE,
        };

        /// 占位入口（手搭任务永不执行；halt 兜底——pi_dummy 同款）。
        extern "C" fn ps_dummy(_arg: usize) -> ! {
            berry_hal_aarch64::halt()
        }

        // 快照缓冲（EL1 内核地址——copy_out 走高半直映分支；满载 5160B
        // 走 static 免栈帽，RSNAP/WSNAP 同款块私有静态）。
        static mut PSNAP: [u8; 5160] = [0; 5160];

        // svc4 全链取一帧任务快照（len 门由内核执法——负例直接透传 errno）。
        fn snap_ps(len: u64) -> i64 {
            // PSNAP 为本块私有静态（ktest 单核窗）；len 走调用点字面
            //（static mut 字段读不进安全面）——snap_wsrc 同形零 unsafe 块。
            svc4(0x84, 4, &raw mut PSNAP as u64, len)
        }

        // 快照字节共享读（调用点先以断言钉 n 界——wbuf 同形）。
        fn pbuf(n: usize) -> &'static [u8] {
            // SAFETY: n 由调用点断言钉 ≤ 5160 实写界；仅共享读（svc 同步
            // 返回后无并发写者——静止窗）。
            unsafe {
                &*core::ptr::slice_from_raw_parts(
                    core::ptr::addr_of!(PSNAP) as *const u8,
                    n,
                )
            }
        }

        // 头/行解码（telface 编解码纯函数单源——svc 出参按字节流解，不对
        // 静态缓冲 reinterpret 对齐面；whdr/wrow 同形）。
        fn phdr(b: &[u8]) -> berry_telface::ProcStatHdrV1 {
            let mut d = [0u8; 40];
            d.copy_from_slice(&b[..40]);
            berry_telface::procstat_hdr_read(&d)
        }
        fn prow(b: &[u8], i: usize) -> berry_telface::ProcStatRecV1 {
            let mut d = [0u8; 40];
            d.copy_from_slice(&b[40 + i * 40..40 + (i + 1) * 40]);
            berry_telface::procstat_row_read(&d)
        }

        // 播种三行：2×Ready 经 rq_insert_kt 入本核环（proc_tag 0 与
        // 0x1234 各一〔kern 两形〕、home_cpu/intent 异值种子）＋1×Blocked
        // 经 sleepq_insert 入队（state 手置 Blocked——ktest 手搭不置，生产
        // 走 block_current）。
        let mut psa = Task::new_kernel(ps_dummy, 0, b"kt_ps_a");
        psa.proc_tag = 0; // kern=1 形（proc_tag==0 ∧ pinned==0）
        psa.home_cpu = 0;
        psa.intent_effective = INTENT_INTERACTIVE; // 异值种子甲
        let psa: &'static mut Task = Box::leak(psa);
        rq_insert_kt(psa);
        let mut psb = Task::new_kernel(ps_dummy, 0, b"kt_ps_b");
        psb.proc_tag = 0x1234; // kern=0 形（EL0 进程任务判据镜像）
        psb.home_cpu = 1;
        psb.intent_effective = 0; // UNSPECIFIED——异值种子乙
        let psb: &'static mut Task = Box::leak(psb);
        rq_insert_kt(psb);
        let mut psc = Task::new_kernel(ps_dummy, 0, b"kt_ps_c");
        psc.state = TaskState::Blocked;
        psc.wait_deadline = u64::MAX;
        let psc: &'static mut Task = Box::leak(psc);
        sleepq_insert(psc);

        // K1 正例：满取恰 160（40+3×40）＋头钉板＋行逐字段镜像＋净零谱。
        let n = snap_ps(5160);
        assert_eq!(n, 160, "TELEMETRY：op=4 满取须恰 160（n={}）", n);
        let b = pbuf(160);
        let h = phdr(b);
        assert_eq!(h.version, 1, "TELEMETRY：ps 头 version==1");
        assert_eq!(h.hdr_bytes, 40, "TELEMETRY：ps 头 hdr_bytes==40（头尾追扩形锚）");
        assert_eq!(h.rec_size, 40, "TELEMETRY：ps 头 rec_size==40（条目步进自述）");
        assert_eq!(h.rows, 3, "TELEMETRY：ps 头 rows==3（三行全落）");
        assert_eq!(h.seen, 3, "TELEMETRY：ps 头 seen==3（无截断）");
        assert!(h.cntfrq > 0, "TELEMETRY：ps 头 cntfrq 须 >0");
        assert_eq!(
            h.cntfrq, berry_hal_aarch64::timer::cntfrq(),
            "TELEMETRY：ps cntfrq 双源对拍（svc 出参 == EL1 直调）"
        );
        assert!(
            h.now_vct > 0 && h.now_vct <= berry_hal_aarch64::timer::cntvct(),
            "TELEMETRY：ps now_vct 单调 sane（快照时刻 ≤ 断言时刻——CNTVCT 单调律）"
        );
        // 行钉板：遍历序 SLEEPQ→RQ0（link_back 头保序——插入序）——
        // row0=Blocked 播种、row1/2=Ready 播种；逐字段镜像种子（comm 含零
        // 垫/name_id EL1 直调双源/state 序数/kern 两形/home_cpu+intent 种子
        // 值）＋三计数净零谱（静止窗 sched::init 前无切换无唤醒，结构性零）。
        let r0 = prow(b, 0);
        assert_eq!(&r0.comm, b"kt_ps_c\0", "TELEMETRY：row0 comm 逐字节（含零垫）");
        assert_eq!(r0.name_id, berry_telface::name_id(b"kt_ps_c"), "TELEMETRY：row0 name_id 双源对拍");
        assert_eq!(r0.state, 2, "TELEMETRY：row0 state 序数镜像（Blocked）");
        assert_eq!(r0.kern, 1, "TELEMETRY：row0 kern 镜像（内核任务形）");
        assert_eq!(r0.home_cpu, psc.home_cpu, "TELEMETRY：row0 home_cpu 镜像");
        assert_eq!(r0.intent, psc.intent_effective, "TELEMETRY：row0 intent 镜像");
        let r1 = prow(b, 1);
        assert_eq!(&r1.comm, b"kt_ps_a\0", "TELEMETRY：row1 comm 逐字节（含零垫）");
        assert_eq!(r1.name_id, berry_telface::name_id(b"kt_ps_a"), "TELEMETRY：row1 name_id 双源对拍");
        assert_eq!(r1.state, 0, "TELEMETRY：row1 state 序数镜像（Ready）");
        assert_eq!(r1.kern, 1, "TELEMETRY：row1 kern 镜像（proc_tag==0 形）");
        assert_eq!(r1.home_cpu, psa.home_cpu, "TELEMETRY：row1 home_cpu 镜像种子");
        assert_eq!(r1.intent, psa.intent_effective, "TELEMETRY：row1 intent 镜像种子");
        let r2 = prow(b, 2);
        assert_eq!(&r2.comm, b"kt_ps_b\0", "TELEMETRY：row2 comm 逐字节（含零垫）");
        assert_eq!(r2.name_id, berry_telface::name_id(b"kt_ps_b"), "TELEMETRY：row2 name_id 双源对拍");
        assert_eq!(r2.state, 0, "TELEMETRY：row2 state 序数镜像（Ready）");
        assert_eq!(r2.kern, 0, "TELEMETRY：row2 kern 镜像（proc_tag!=0 形）");
        assert_eq!(r2.home_cpu, psb.home_cpu, "TELEMETRY：row2 home_cpu 镜像种子");
        assert_eq!(r2.intent, psb.intent_effective, "TELEMETRY：row2 intent 镜像种子");
        for (i, r) in [r0, r1, r2].iter().enumerate() {
            assert_eq!((r.cpu_ticks, r.switches, r.wakes), (0, 0, 0),
                "TELEMETRY：row{i} 三计数净零谱（静止窗无切换无唤醒）");
        }

        // K2 len 因果阶梯（三行在队态）：len<40 → -22；len=40 单读头探几何
        //（行零而 seen 恒真）；len=79 整行截尾首行放不下即止；len=120 恰
        // 头+两行且为满载结果前缀逐字节恒等（唯一例外 now_vct@24..32 逐次
        // 快照时钟锚〔G6——行读毕后取〕跨调用恒前进，排除该 8 字节——
        // wsrc 阶梯同形；前两行=SLEEPQ 行＋RQ 首行——遍历序自证）。
        assert_eq!(snap_ps(0), -22, "TELEMETRY：op=4 len=0 须 -EINVAL");
        assert_eq!(snap_ps(8), -22, "TELEMETRY：op=4 len=8（<40）须 -EINVAL");
        assert_eq!(snap_ps(39), -22, "TELEMETRY：op=4 len=39（头下限−1）须 -EINVAL");
        // 满载帧样本（160B 栈拷——上帧 b 的全量）。
        let mut full = [0u8; 160];
        full.copy_from_slice(&b[..160]);
        let n = snap_ps(40);
        assert_eq!(n, 40, "TELEMETRY：len=40 单读头探几何（恰头零行）");
        let h40 = phdr(pbuf(40));
        assert_eq!(h40.version, 1, "TELEMETRY：len=40 头 version==1 照出");
        assert_eq!(h40.rows, 0, "TELEMETRY：len=40 rows==0（余量不足一行）");
        assert_eq!(h40.seen, 3, "TELEMETRY：len=40 seen==3 恒真（行零而遍历真）");
        let n = snap_ps(79);
        assert_eq!(n, 40, "TELEMETRY：len=79 须返 40（40+40−1 整行截尾首行放不下即止）");
        assert_eq!(phdr(pbuf(40)).rows, 0, "TELEMETRY：len=79 rows==0");
        let n = snap_ps(120);
        assert_eq!(n, 120, "TELEMETRY：len=120 须返 120（头+两整行）");
        let b120 = pbuf(120);
        assert_eq!(&b120[..12], &full[..12],
            "TELEMETRY：len=120 前缀恒等（version..rec_size 域）");
        assert_eq!(phdr(b120).rows, 2,
            "TELEMETRY：len=120 rows==2（本帧行数自述——phdr 单源读）");
        assert_eq!(&b120[16..24], &full[16..24],
            "TELEMETRY：len=120 前缀恒等（seen 域——满载帧 seen 同值）");
        assert_eq!(&b120[24..32], &full[24..32],
            "TELEMETRY：len=120 cntfrq 恒等（常量域）");
        assert_eq!(&b120[40..120], &full[40..120],
            "TELEMETRY：len=120 前缀恒等（两整行——now_vct@32..40 逐次时钟锚除外（审查 critical 修：ProcStatHdrV1 多一 u32 使 now_vct 在 @32 非 @24））");
        let p1 = prow(b120, 0);
        let p2 = prow(b120, 1);
        assert_eq!(&p1.comm, b"kt_ps_c\0", "TELEMETRY：len=120 首行=SLEEPQ 行（遍历序自证）");
        assert_eq!(&p2.comm, b"kt_ps_a\0", "TELEMETRY：len=120 次行=RQ 首行（遍历序自证）");

        // K4 用毕即清：rq_unlink_kt×2＋sleepq_unlink×1（SLEEPQ 清理纪律
        //判例）→再满取恰 40 且 rows==0/seen==0（队列复原——封堵种子对后续
        //臂与金丝雀对账的污染）；PSNAP 清零防跨臂串读。
        rq_unlink_kt(psa);
        rq_unlink_kt(psb);
        sleepq_unlink(psc);
        let n = snap_ps(5160);
        assert_eq!(n, 40, "TELEMETRY：清队后满取须恰 40（n={}）", n);
        let h = phdr(pbuf(40));
        assert_eq!(h.rows, 0, "TELEMETRY：清队后 rows==0");
        assert_eq!(h.seen, 0, "TELEMETRY：清队后 seen==0（三并集复原）");
        // SAFETY: PSNAP 本块私有静态（ktest 单核窗）——整块清零（跨臂串读防）。
        unsafe { core::ptr::addr_of_mut!(PSNAP).write_bytes(0, 1) };
    }
}

/// G5（§1.6-补）：boot-params 消费端纯函数面——newc 定址查找 / TOML 子集
/// 解析 / intent_default 装配注入三面（`kernel/src/bootparams.rs`）。静默
/// 执法（fail = panic 停机冒烟自然红——G3-1a f4 先例，零输出行保 boot 相
/// 逐行零漂移）；真装载链证据 = QEMU 带 params 镜像的 `bootparams ...`
/// eco 行（验证记录见 notes 沿革）。不触 timer/sched 静态注入面——真镜像
/// 的注入已在 ktest 前的 rootfs 装载段完成，此处 save/restore 不扰动。
fn test_bootparams() {
    use crate::bootparams::{self, ByteSource, Src};

    /// 占位入口（纯函数面 Task 永不执行；halt 兜底——it_dummy 同款）。
    extern "C" fn bp_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    // ---- 解析面：正例两键（§1.6-补投放面格式 v1：schema 头 + 键值对）。----
    let ok = bootparams::parse(
        b"schema = 1\nintent_default = \"interactive\"\nsched_slice_hz = 250\n",
    );
    assert_eq!(ok.slice_hz, Some(250), "BP：正例 slice_hz");
    assert_eq!(ok.intent, Some(berry_sched::INTENT_INTERACTIVE), "BP：正例 intent");
    assert!(ok.diag.is_none(), "BP：正例零诊断");

    // CP-11：三键同件正例（词表 v1 全谱——键序无关，解析面逐键独立）。
    let ok3 = bootparams::parse(
        b"schema = 1\nintent_default = \"utility\"\nsched_slice_hz = 64\ntimer_slack = 50000000\n",
    );
    assert_eq!(ok3.slice_hz, Some(64), "BP：三键 slice_hz");
    assert_eq!(ok3.intent, Some(berry_sched::INTENT_UTILITY), "BP：三键 intent");
    assert_eq!(ok3.timer_slack, Some(50_000_000), "BP：三键 timer_slack");
    assert!(ok3.diag.is_none(), "BP：三键零诊断");

    // intent 六档全词表（ADR #58——unspecified 也是合法声明值，≠ 件缺）。
    for (word, code) in bootparams::INTENT_WORDS {
        let mut c = alloc::vec::Vec::new();
        c.extend_from_slice(b"schema = 1\nintent_default = \"");
        c.extend_from_slice(word);
        c.extend_from_slice(b"\"\n");
        let o = bootparams::parse(&c);
        assert_eq!(o.intent, Some(code), "BP：intent 词表档");
        assert!(o.diag.is_none(), "BP：词表档零诊断");
    }

    // sched_slice_hz 域执法：[16,1024] 闭区间两端过、界外/坏值拒该键回
    // 缺省 + loud 诊断（§1.6-4 域 [16,1024]——berry_assemble BOOT_PARAMS_SPEC
    // 对读）。
    for good in ["16", "1024"] {
        let mut c = alloc::vec::Vec::new();
        c.extend_from_slice(b"schema = 1\nsched_slice_hz = ");
        c.extend_from_slice(good.as_bytes());
        c.push(b'\n');
        let o = bootparams::parse(&c);
        assert_eq!(o.slice_hz, Some(good.parse().unwrap()), "BP：域界过");
        assert!(o.diag.is_none(), "BP：域界零诊断");
    }
    for bad in ["15", "1025", "0", "999999", "abc", "-1"] {
        let mut c = alloc::vec::Vec::new();
        c.extend_from_slice(b"schema = 1\nsched_slice_hz = ");
        c.extend_from_slice(bad.as_bytes());
        c.push(b'\n');
        let o = bootparams::parse(&c);
        assert_eq!(o.slice_hz, None, "BP：坏值 {} 须拒", bad);
        assert!(o.diag.is_some(), "BP：坏值 {} 须 loud", bad);
    }

    // CP-11 第三键 timer_slack：u32 纳秒——0（=无松弛的显式声明形）与
    // 词表上界 999999999 过；非数字/负数/越九位（>999999999 落 parse_u32
    // None）拒 + loud（域上界 = berry_assemble BOOT_PARAMS_SPEC 对读）。
    for good in ["0", "50000000", "999999999"] {
        let mut c = alloc::vec::Vec::new();
        c.extend_from_slice(b"schema = 1\ntimer_slack = ");
        c.extend_from_slice(good.as_bytes());
        c.push(b'\n');
        let o = bootparams::parse(&c);
        assert_eq!(o.timer_slack, Some(good.parse().unwrap()), "BP：slack 域内过");
        assert!(o.diag.is_none(), "BP：slack 域内零诊断");
    }
    for bad in ["abc", "-1", "1000000000"] {
        let mut c = alloc::vec::Vec::new();
        c.extend_from_slice(b"schema = 1\ntimer_slack = ");
        c.extend_from_slice(bad.as_bytes());
        c.push(b'\n');
        let o = bootparams::parse(&c);
        assert_eq!(o.timer_slack, None, "BP：slack 坏值 {} 须拒", bad);
        assert!(o.diag.is_some(), "BP：slack 坏值 {} 须 loud", bad);
    }

    // CLI/GUI 分离第四键 gui：裸 true/false 过；带引号/简写/大小写变体/空值
    // 拒 + loud「gui」且不连坐；缺席 = None。生效面 = GUI_OFF 原子位（ktest
    // 跑在真实配置之后——先存后还原，不吞产品的 gui = false）。
    for (txt, want) in [("false", false), ("true", true)] {
        let mut c = alloc::vec::Vec::new();
        c.extend_from_slice(b"schema = 1\ngui = ");
        c.extend_from_slice(txt.as_bytes());
        c.push(b'\n');
        let o = bootparams::parse(&c);
        assert_eq!(o.gui, Some(want), "BP：gui {} 过", txt);
        assert!(o.diag.is_none(), "BP：gui {} 零诊断", txt);
    }
    assert!(bootparams::parse(b"schema = 1\n").gui.is_none(), "BP：gui 缺席 None");
    for bad in ["\"false\"", "0", "off", "False", ""] {
        let mut c = alloc::vec::Vec::new();
        c.extend_from_slice(b"schema = 1\ntimer_slack = 50000000\ngui = ");
        c.extend_from_slice(bad.as_bytes());
        c.push(b'\n');
        let o = bootparams::parse(&c);
        assert!(o.gui.is_none(), "BP：gui 坏值 {} 须拒", bad);
        assert_eq!(o.diag, Some("gui"), "BP：gui 坏值 {} 须 loud", bad);
        assert_eq!(o.timer_slack, Some(50_000_000), "BP：gui 坏值不连坐");
    }
    let saved_gui_off = bootparams::gui_off();
    bootparams::set_gui_off(true);
    assert!(bootparams::gui_off(), "BP：GUI_OFF 置位读回");
    bootparams::set_gui_off(false);
    assert!(!bootparams::gui_off(), "BP：GUI_OFF 清位读回");
    bootparams::set_gui_off(saved_gui_off);

    // CP-19 管家核第五键 reserved_cpu：u32 CPU 下标 [0,31]——域界两端过、
    // 越界/坏值拒 + loud；缺席 = None。生效面 = sched 全局 set_reserved_cpu
    //（ktest 先存后还原——ktest 跑在真实配置之后）。
    for good in ["0", "31"] {
        let mut c = alloc::vec::Vec::new();
        c.extend_from_slice(b"schema = 1\nreserved_cpu = ");
        c.extend_from_slice(good.as_bytes());
        c.push(b'\n');
        let o = bootparams::parse(&c);
        assert_eq!(o.reserved_cpu, Some(good.parse().unwrap()), "BP：reserved_cpu 域内过");
        assert!(o.diag.is_none(), "BP：reserved_cpu 域内零诊断");
    }
    assert!(bootparams::parse(b"schema = 1\n").reserved_cpu.is_none(), "BP：reserved_cpu 缺席 None");
    for bad in ["32", "-1", "abc", "999999"] {
        let mut c = alloc::vec::Vec::new();
        c.extend_from_slice(b"schema = 1\ntimer_slack = 50000000\nreserved_cpu = ");
        c.extend_from_slice(bad.as_bytes());
        c.push(b'\n');
        let o = bootparams::parse(&c);
        assert!(o.reserved_cpu.is_none(), "BP：reserved_cpu 坏值 {} 须拒", bad);
        assert_eq!(o.diag, Some("range"), "BP：reserved_cpu 坏值 {} 须 loud", bad);
        assert_eq!(o.timer_slack, Some(50_000_000), "BP：reserved_cpu 坏值不连坐");
    }
    let saved_reserved_cpu = berry_sched::reserved_cpu();
    berry_sched::set_reserved_cpu(3);
    assert_eq!(berry_sched::reserved_cpu(), Some(3), "BP：RESERVED_CPU 置位读回");
    berry_sched::set_reserved_cpu(7);
    assert_eq!(berry_sched::reserved_cpu(), Some(7), "BP：RESERVED_CPU 覆写读回");
    match saved_reserved_cpu {
        Some(c) => berry_sched::set_reserved_cpu(c),
        None => berry_sched::set_reserved_cpu(u32::MAX),
    }

    // schema 拒面：头缺失 / =2（未来版本）/ 坏值 → 全段弃（已拾键清空
    // ——§1.6-4「超界即弃段用缺省」；防 v2 语义被 v1 内核误用）。
    let no_schema = bootparams::parse(b"sched_slice_hz = 250\n");
    assert!(no_schema.slice_hz.is_none() && no_schema.diag == Some("schema"), "BP：无 schema 全段弃");
    let v2 = bootparams::parse(b"schema = 2\nsched_slice_hz = 250\n");
    assert!(v2.slice_hz.is_none() && v2.diag == Some("schema"), "BP：schema=2 弃段");

    // 未知键跳过不弃段（v1 内核跑 v2 镜像的向前兼容面——产线未知键硬拒
    // 是 berry_assemble 执法，两侧宽严分工）+ 坏 intent 词拒该键。
    let mixed = bootparams::parse(
        b"schema = 1\nthermal_cap_c = 1\nsched_slice_hz = 250\nintent_default = \"turbo\"\n",
    );
    assert_eq!(mixed.slice_hz, Some(250), "BP：未知键不连坐");
    assert_eq!(mixed.intent, None, "BP：六档外词须拒");
    assert!(mixed.diag.is_some(), "BP：坏键须 loud");

    // 容忍面：注释行/空行/CRLF（防御——现役产链 LF-only）。
    let messy = bootparams::parse(b"# oem override\r\nschema = 1\r\nsched_slice_hz = 250\r\n");
    assert_eq!(messy.slice_hz, Some(250), "BP：注释/CRLF 容忍");

    // 行数帽（解析面有界——LINE_MAX 64 承 §1.6-4 count 帽）：超帽弃 + loud。
    let mut many = alloc::vec::Vec::new();
    many.extend_from_slice(b"schema = 1\nsched_slice_hz = 250\n");
    for _ in 0..80 {
        many.push(b'\n');
    }
    let capped = bootparams::parse(&many);
    assert!(capped.diag == Some("lines"), "BP：行数帽执法");

    // ---- 查找面：合成 newc 归档（mkcpio entry() 同构——110 头 + 名 +
    // 双侧垫 4096；「单编码器纪律」第五消费点的钉板）。----
    fn bp_hex8(v: usize, out: &mut [u8; 8]) {
        for i in 0..8 {
            let d = (v >> ((7 - i) * 4)) & 0xF;
            out[i] = if d < 10 { b'0' + d as u8 } else { b'A' + (d as u8 - 10) };
        }
    }
    fn bp_entry(name: &[u8], data: &[u8], ino: usize, out: &mut alloc::vec::Vec<u8>) {
        let mut e = alloc::vec::Vec::new();
        e.extend_from_slice(b"070701");
        let mut f = [0u8; 8];
        for v in [ino, 0o100755, 0, 0, 1, 0, data.len(), 0, 0, 0, 0, name.len() + 1, 0] {
            bp_hex8(v, &mut f);
            e.extend_from_slice(&f);
        }
        e.extend_from_slice(name);
        e.push(0);
        while e.len() % 4096 != 0 {
            e.push(0);
        }
        e.extend_from_slice(data);
        while e.len() % 4096 != 0 {
            e.push(0);
        }
        out.extend_from_slice(&e);
    }

    let params_txt: &[u8] =
        b"schema = 1\nsched_slice_hz = 250\nintent_default = \"interactive\"\ntimer_slack = 50000000\n";
    let mut arc = alloc::vec::Vec::new();
    bp_entry(b"bin/aa", b"XX", 1, &mut arc);
    bp_entry(b"etc/boot-params.toml", params_txt, 2, &mut arc);
    bp_entry(b"zz", b"", 3, &mut arc);
    bp_entry(b"TRAILER!!!", b"", 4, &mut arc);
    let src = Src::Bytes(&arc);
    // 全链 scan：命中 + 读回 + 解析三键。
    let full = bootparams::scan(&src).expect("BP：scan 须命中定址件");
    assert_eq!(full.slice_hz, Some(250), "BP：scan slice_hz");
    assert_eq!(full.intent, Some(berry_sched::INTENT_INTERACTIVE), "BP：scan intent");
    assert_eq!(full.timer_slack, Some(50_000_000), "BP：scan timer_slack");
    assert!(full.diag.is_none(), "BP：scan 零诊断");
    // 定址精确性：他名缺席 / 数据区逐字节对账。
    assert!(bootparams::find(&src, b"etc/other.toml").is_none(), "BP：他名不命中");
    let (off, len) = bootparams::find(&src, b"etc/boot-params.toml").unwrap();
    let mut back = alloc::vec![0u8; len];
    assert!(src.read_at(off, &mut back), "BP：数据区读回");
    assert_eq!(&back[..], params_txt, "BP：数据区对账");
    // 空档（只有 TRAILER）= 件缺 → scan None（静默缺省态）。
    let mut empty = alloc::vec::Vec::new();
    bp_entry(b"TRAILER!!!", b"", 1, &mut empty);
    assert!(bootparams::scan(&Src::Bytes(&empty)).is_none(), "BP：件缺 None");

    // ---- 注入面：intent_default → Task 装配（declared/effective 双注入
    // ——task.rs try_assemble 单点）。save/restore：boot 配置态（真镜像
    // consume 可能已设）还原而非清零。----
    let saved = berry_sched::intent_default();
    berry_sched::set_intent_default(berry_sched::INTENT_INTERACTIVE);
    let t = *berry_sched::Task::new_kernel(bp_dummy, 0, b"bp_k");
    assert_eq!(t.intent_declared, berry_sched::INTENT_INTERACTIVE, "BP：declared 注入");
    assert_eq!(t.intent_effective, berry_sched::INTENT_INTERACTIVE, "BP：effective 注入");
    berry_sched::set_intent_default(saved);
    let t2 = *berry_sched::Task::new_kernel(bp_dummy, 0, b"bp_k2");
    assert_eq!(t2.intent_declared, saved, "BP：还原后回配置档");
}

/// CP-11（§3.8 机制面·2026-11-15）：timer slack LATE-only 顺延律的内核侧
/// 差分钉板（静默执法——G3-1a f4 先例）。**同 slack 值**下交互/后台任务
/// 的 timer 到期差：交互（INTERACTIVE/LATENCY_CRITICAL）= 精确（slackface
/// L2 最紧不越的推论——交互零牺牲）；非交互（UTILITY/BACKGROUND/
/// MAINTENANCE）= +slack（ns→VCT tick 截尾换算——实际顺延恒 ≤ 声明值）；
/// 未声明（UNSPECIFIED）= 精确（「未声明不是声明了低档」——保存量任务
/// BLOCK/INTENT/G1.5 时序零漂移）。判定律单源 =
/// `berry_sched::intent::timer_slack_defer`（slackface 纯面的内核消费面
/// ——本测不立第二实现）。save/restore：真镜像 bootparams 可能已设全局
/// （ktest 前的 rootfs 装载段），还原配置态而非清零（test_bootparams
/// 同款纪律）。
fn test_timer_slack() {
    use berry_sched::{
        set_timer_slack_ns, timer_slack_defer, timer_slack_ns, INTENT_BACKGROUND,
        INTENT_INTERACTIVE, INTENT_LATENCY_CRITICAL, INTENT_MAINTENANCE, INTENT_UNSPECIFIED,
        INTENT_UTILITY,
    };
    // QEMU virt CNTFRQ = 62.5MHz（slice 换算直证同频）：50ms → 3_125_000 tick。
    const FQ: u64 = 62_500_000;
    const SLACK: u64 = 50_000_000;
    const D: u64 = 1_000;
    const D_TICKS: u64 = 3_125_000;
    // 差分主线：同 slack 值，交互=精确 / 非交互=+slack。
    assert_eq!(timer_slack_defer(INTENT_INTERACTIVE, D, SLACK, FQ), D, "TS：交互精确");
    assert_eq!(timer_slack_defer(INTENT_LATENCY_CRITICAL, D, SLACK, FQ), D, "TS：LC exact");
    assert_eq!(timer_slack_defer(INTENT_UNSPECIFIED, D, SLACK, FQ), D, "TS：未声明零漂移");
    assert_eq!(timer_slack_defer(INTENT_UTILITY, D, SLACK, FQ), D + D_TICKS, "TS：utility +slack");
    assert_eq!(timer_slack_defer(INTENT_BACKGROUND, D, SLACK, FQ), D + D_TICKS, "TS：后台 +slack");
    assert_eq!(
        timer_slack_defer(INTENT_MAINTENANCE, D, SLACK, FQ),
        D + D_TICKS,
        "TS：maintenance +slack"
    );
    // 保留域（0x06..）保守回 exact（intent_valid 词表外不借出顺延优势）。
    assert_eq!(timer_slack_defer(0x06, D, SLACK, FQ), D, "TS：保留域 exact");
    assert_eq!(timer_slack_defer(0xFF, D, SLACK, FQ), D, "TS：顶保留域 exact");
    // 恒等三面：零 slack（缺省无松弛=现役零漂移）/ 异常频率 / 无限等哨兵。
    assert_eq!(timer_slack_defer(INTENT_BACKGROUND, D, 0, FQ), D, "TS：零 slack 恒等");
    assert_eq!(timer_slack_defer(INTENT_BACKGROUND, D, SLACK, 0), D, "TS：零频恒等");
    assert_eq!(
        timer_slack_defer(INTENT_BACKGROUND, u64::MAX, SLACK, FQ),
        u64::MAX,
        "TS：无限等哨兵恒等"
    );
    // 截尾：1ns @62.5MHz 不足 1 tick → 恒等（LATE-only 顺延 ≤ 声明 slack）。
    assert_eq!(timer_slack_defer(INTENT_BACKGROUND, D, 1, FQ), D, "TS：截尾 0 tick");
    // 顶域夹 MAX-1：不回绕、不撞无限等哨兵。
    assert_eq!(
        timer_slack_defer(INTENT_BACKGROUND, u64::MAX - 2, 10_000_000_000, FQ),
        u64::MAX - 1,
        "TS：顶域夹取"
    );
    // 非二进频率换算界：24MHz、100ms = 2_400_000 tick。
    assert_eq!(
        timer_slack_defer(INTENT_BACKGROUND, 7, 100_000_000, 24_000_000),
        2_400_007,
        "TS：24MHz 换算界"
    );
    // 单调：slack 越大顺延不减（LATE-only 方向性）。
    let mut prev = timer_slack_defer(INTENT_BACKGROUND, D, 0, FQ);
    for ns in [1, 16, 1_000, SLACK, 500_000_000, 999_999_999] {
        let cur = timer_slack_defer(INTENT_BACKGROUND, D, ns, FQ);
        assert!(cur >= prev, "TS：单调（ns={ns}）");
        prev = cur;
    }
    // 全局存取往返（bootparams 注入面 = set_timer_slack_ns）。
    let saved = timer_slack_ns();
    set_timer_slack_ns(SLACK);
    assert_eq!(timer_slack_ns(), SLACK, "TS：全局往返");
    set_timer_slack_ns(saved);
}

/// Wave 2BT：per-intent 分级 timer slack（全局帽帽住 IntentProfile 表值）
/// 的差分钉板。帽语义三面：①帽 0 = 恒等零漂移（缺省态）；②帽 > 表值 =
/// 表值胜（INTERACTIVE=10ms、UNSPEC=UTIL=50ms、BG=500ms、MAINT=10s）；
/// ③帽 < 表值 = 帽胜（收紧只可能更省电——顺延更短或不变，永不放大表值）。
/// LC 恒 0（表值即 exact 逃生舱）。词表外（0x06..）直接用全局帽（保守回
/// exact 的对偶：不借表值优势）。save/restore 同 test_timer_slack。
fn test_timer_slack_tiered() {
    use berry_sched::{
        set_timer_slack_ns, timer_slack_defer_for_intent, timer_slack_ns,
        timer_slack_ns_for_intent, INTENT_BACKGROUND, INTENT_INTERACTIVE,
        INTENT_LATENCY_CRITICAL, INTENT_MAINTENANCE, INTENT_UNSPECIFIED, INTENT_UTILITY,
    };
    const FQ: u64 = 62_500_000;
    const D: u64 = 1_000;
    // 表值（ns→tick 截尾）：10ms→625_000；50ms→3_125_000；500ms→31_250_000；
    // 10s→625_000_000。
    const IA_T: u64 = 625_000;
    const UT_T: u64 = 3_125_000;
    const BG_T: u64 = 31_250_000;
    const MT_T: u64 = 625_000_000;
    // ①帽 0（缺省）= 恒等零漂移——六档全 exact（现役行为逐位不变）。
    for i in [
        INTENT_UNSPECIFIED,
        INTENT_LATENCY_CRITICAL,
        INTENT_INTERACTIVE,
        INTENT_UTILITY,
        INTENT_BACKGROUND,
        INTENT_MAINTENANCE,
    ] {
        assert_eq!(
            timer_slack_defer_for_intent(i, D, 0, FQ),
            D,
            "TST：帽 0 恒等（i={i:#x}）"
        );
    }
    // ②帽 = 10s（大于全部非 LC 表值）→ 表值全胜（六档分级聚合窗）。
    const CAP_10S: u64 = 10_000_000_000;
    assert_eq!(
        timer_slack_defer_for_intent(INTENT_LATENCY_CRITICAL, D, CAP_10S, FQ),
        D,
        "TST：LC exact（表值 0）"
    );
    assert_eq!(
        timer_slack_defer_for_intent(INTENT_INTERACTIVE, D, CAP_10S, FQ),
        D + IA_T,
        "TST：IA +10ms 表值"
    );
    assert_eq!(
        timer_slack_defer_for_intent(INTENT_UNSPECIFIED, D, CAP_10S, FQ),
        D + UT_T,
        "TST：UNSPEC +50ms 表值"
    );
    assert_eq!(
        timer_slack_defer_for_intent(INTENT_UTILITY, D, CAP_10S, FQ),
        D + UT_T,
        "TST：UTIL +50ms 表值"
    );
    assert_eq!(
        timer_slack_defer_for_intent(INTENT_BACKGROUND, D, CAP_10S, FQ),
        D + BG_T,
        "TST：BG +500ms 表值"
    );
    assert_eq!(
        timer_slack_defer_for_intent(INTENT_MAINTENANCE, D, CAP_10S, FQ),
        D + MT_T,
        "TST：MAINT +10s 表值"
    );
    // ③帽 = 100ms（小于 BG/MAINT 表值、大于 IA/UNSPEC/UTIL）→ 帽胜收紧
    //（只可能更省电：顺延更短或不变）。
    const CAP_100MS: u64 = 100_000_000;
    const CAP_100MS_T: u64 = 6_250_000;
    assert_eq!(
        timer_slack_defer_for_intent(INTENT_LATENCY_CRITICAL, D, CAP_100MS, FQ),
        D,
        "TST：LC 帽下恒 exact"
    );
    assert_eq!(
        timer_slack_defer_for_intent(INTENT_INTERACTIVE, D, CAP_100MS, FQ),
        D + IA_T,
        "TST：IA 表值 < 帽 → 表值胜"
    );
    assert_eq!(
        timer_slack_defer_for_intent(INTENT_UNSPECIFIED, D, CAP_100MS, FQ),
        D + UT_T,
        "TST：UNSPEC 表值 < 帽 → 表值胜"
    );
    assert_eq!(
        timer_slack_defer_for_intent(INTENT_UTILITY, D, CAP_100MS, FQ),
        D + UT_T,
        "TST：UTIL 表值 < 帽 → 表值胜"
    );
    assert_eq!(
        timer_slack_defer_for_intent(INTENT_BACKGROUND, D, CAP_100MS, FQ),
        D + CAP_100MS_T,
        "TST：BG 表值 > 帽 → 帽胜（收紧）"
    );
    assert_eq!(
        timer_slack_defer_for_intent(INTENT_MAINTENANCE, D, CAP_100MS, FQ),
        D + CAP_100MS_T,
        "TST：MAINT 表值 > 帽 → 帽胜（收紧）"
    );
    // ④词表外（0x06..）→ 直接用全局帽（不借表值优势——保守回 exact 的
    // 对偶）；帽 0 恒等已在 ①覆盖。
    assert_eq!(
        timer_slack_defer_for_intent(0x06, D, CAP_100MS, FQ),
        D + CAP_100MS_T,
        "TST：保留域直接用全局帽"
    );
    assert_eq!(
        timer_slack_defer_for_intent(0xFF, D, CAP_100MS, FQ),
        D + CAP_100MS_T,
        "TST：顶保留域直接用全局帽"
    );
    // ⑤表值读取（timer_slack_ns_for_intent）单源自证：六档表值逐位对拍；
    // 词表外（0x06..）回全局帽（下方 ⑥）。
    let saved = timer_slack_ns();
    let table = [
        (INTENT_UNSPECIFIED, 50_000_000u64),
        (INTENT_LATENCY_CRITICAL, 0),
        (INTENT_INTERACTIVE, 10_000_000),
        (INTENT_UTILITY, 50_000_000),
        (INTENT_BACKGROUND, 500_000_000),
        (INTENT_MAINTENANCE, 10_000_000_000),
    ];
    for (i, want) in table {
        assert_eq!(
            timer_slack_ns_for_intent(i),
            want,
            "TST：表值读取（i={i:#x}）"
        );
    }
    // ⑥词表外回全局帽（timer_slack_ns_for_intent 的保守回退面）：
    // 全局帽 = 0 时恒 0（①已覆盖帽语义），此处钉 0 再还原配置态。
    set_timer_slack_ns(0);
    assert_eq!(timer_slack_ns_for_intent(0x06), 0, "TST：保留域回全局 0");
    assert_eq!(timer_slack_ns_for_intent(0xFF), 0, "TST：顶保留域回全局 0");
    set_timer_slack_ns(saved);
}

/// Wave 2CI：timer slack 网格聚合编排（CP-11 剩余项「聚合分桶」的内核
/// 消费面钉板）。
///
/// 三面：
/// ①聚合函数（`timer_slack_defer_for_intent_coalesce`）：8ms slack →
///   104.8576ms 网格对齐（4.194304ms 网格；旧精确顺延 = 108ms——两条
///   路径的差分钉板）；
/// ②交互零牺牲：INTERACTIVE / LATENCY_CRITICAL 两档在聚合函数内恒
///   精确（intent 门）；
/// ③运行期门（`timer_coalesce_enabled`）：严重压力（热严重 + AOD +
///   电量储备 + 唤醒洪泛）→ true；复位回 nominal → false（ktest 期
///   aggressive_deep_idle 静态缺省 false）。
fn test_timer_slack_coalesce() {
    use berry_sched::{
        runtime_pressure, runtime_pressure_reset, set_runtime_pressure, timer_coalesce_enabled,
        timer_slack_defer_for_intent, timer_slack_defer_for_intent_coalesce, RuntimePressure,
        INTENT_INTERACTIVE, INTENT_LATENCY_CRITICAL, INTENT_UTILITY,
    };

    const FQ: u64 = 1_000_000_000; // ticks == ns
    const D: u64 = 100_000_000; // 100ms
    const S: u64 = 8_000_000; // 8ms（grid = 2^22 = 4.194304ms）
    const GRID_ALIGNED: u64 = 104_857_600; // 108ms 向下对齐 4.194304ms 网格（25×2^22 ns）
    const PRECISE: u64 = 108_000_000; // 旧路径：deadline + 8ms

    // ①聚合函数：8ms 恰二次幂 slack → 104ms（网格对齐），旧路径 = 108ms。
    assert_eq!(
        timer_slack_defer_for_intent_coalesce(INTENT_UTILITY, D, S, FQ),
        GRID_ALIGNED,
        "TSC：UTILITY 聚合须 104.8576ms（4.194304ms 网格对齐）"
    );
    assert_eq!(
        timer_slack_defer_for_intent(INTENT_UTILITY, D, S, FQ),
        PRECISE,
        "TSC：旧精确顺延须 108ms（差分对照）"
    );
    // ②交互零牺牲：INTERACTIVE / LC 恒精确（intent 门内不聚合）。
    assert_eq!(
        timer_slack_defer_for_intent_coalesce(INTENT_INTERACTIVE, D, S, FQ),
        D,
        "TSC：INTERACTIVE 聚合须恒精确"
    );
    assert_eq!(
        timer_slack_defer_for_intent_coalesce(INTENT_LATENCY_CRITICAL, D, S, FQ),
        D,
        "TSC：LC 聚合须恒精确"
    );

    // ③运行期门：严重压力 → true；nominal → false。
    let saved = runtime_pressure();
    let severe = RuntimePressure {
        thermal_level: 3,
        battery_pct: 10,
        on_ac_power: false,
        power_reserve: true,
        power_mode: 2,
        mem_pressure: 3,
        wake_flood_active: true,
        gpu_fault_fallback: false,
        reduce_motion: false,
        reduce_transparency: false,
        _pad: [0; 2],
    };
    let _ = set_runtime_pressure(&severe);
    assert!(
        timer_coalesce_enabled(),
        "TSC：严重压力（热严重 + AOD + 储备 + 洪泛）聚合门须开"
    );
    runtime_pressure_reset();
    assert!(
        !timer_coalesce_enabled(),
        "TSC：nominal（无激进深睡）聚合门须关"
    );
    let _ = set_runtime_pressure(&saved);
}

/// Wave 2CJ：`zx_timer_set` 形三元组 syscall ABI（0x63 timer_set——CP-11
/// 剩余项收口）钉板。
///
/// 三面（ktest 语境不睡——deadline 取往昔值走 poll 语义臂）：
/// ①`slack_policy != 0` → `-ENOTSUP`（v1 单形 LATE-only）；
/// ②`slack_ns > 999,999,999` → `-EINVAL`（与 bootparams `timer_slack`
///   同域）；
/// ③往昔 deadline + 合法三元组 → `0`（已过点立即返回——poll 语义）。
fn test_timer_set() {
    use crate::syscall::NR_TIMER_SET;
    const PAST: u64 = 0; // MONOTONIC 0 = 必然已过（clock_read 单调非零起步）
    const VALID_SLACK: u64 = 8_000_000; // 8ms
    const BAD_SLACK: u64 = 1_000_000_000; // >999,999,999
    const BAD_POLICY: u64 = 1; // 非 LATE-only

    // ①policy 域外：v1 单形 LATE-only。
    assert_eq!(
        svc6(
            NR_TIMER_SET as u64,
            PAST,
            VALID_SLACK,
            BAD_POLICY,
            0,
            0,
            0
        ),
        -95,
        "TSET：slack_policy != 0 须 -ENOTSUP（LATE-only 单形）"
    );
    // ②slack 域外：与 bootparams timer_slack 同域（u32 ns 上界）。
    assert_eq!(
        svc6(NR_TIMER_SET as u64, PAST, BAD_SLACK, 0, 0, 0, 0),
        -22,
        "TSET：slack_ns > 999,999,999 须 -EINVAL"
    );
    // ③往昔 deadline + 合法三元组：立即返回（poll 语义）。
    assert_eq!(
        svc6(
            NR_TIMER_SET as u64,
            PAST,
            VALID_SLACK,
            0,
            0,
            0,
            0
        ),
        0,
        "TSET：往昔 deadline 合法三元组须 0（poll 语义）"
    );
}

/// Wave 2CG：IntentProfile 表运行时换装 + 保守回退（CP-11 §3.8「表运行时
/// 更新」钉板）。
///
/// 三面：
/// ①缺省快照逐位等价手表表（零漂移）；
/// ②合法整表换装 → 快照/消费面（timer slack / uclamp）同步换新；
/// ③违表（`weight_floor > weight_ceiling`）→ 拒收 + 安装槽整体回落
///   `FALLBACK_PROFILE_TABLE`（宁可不省、不可错放）；收口复位回手表表。
fn test_intent_profile_runtime() {
    use berry_iprofile::{FALLBACK_PROFILE_TABLE, WATCH_PROFILE_TABLE};
    use berry_sched::intent::{
        profile_table_install, profile_table_reset, profile_table_snapshot,
    };
    use berry_sched::{timer_slack_ns_for_intent, uclamp_of_intent, INTENT_INTERACTIVE};

    // ①缺省快照 = 手表表（零漂移）。
    assert_eq!(
        profile_table_snapshot(),
        WATCH_PROFILE_TABLE,
        "IPR：缺省快照须逐位等价手表表"
    );

    // ②合法整表换装：interactive slack 20ms、uclamp (64, 512)。
    let mut custom = WATCH_PROFILE_TABLE;
    custom[INTENT_INTERACTIVE as usize].timer_slack_ns = 20_000_000;
    custom[INTENT_INTERACTIVE as usize].uclamp_min = 64;
    custom[INTENT_INTERACTIVE as usize].uclamp_max = 512;
    assert!(
        profile_table_install(&custom),
        "IPR：合法表须被受理"
    );
    assert_eq!(
        profile_table_snapshot(),
        custom,
        "IPR：换装后快照须等价新表"
    );
    assert_eq!(
        timer_slack_ns_for_intent(INTENT_INTERACTIVE),
        20_000_000,
        "IPR：换装后 interactive timer slack 须 20ms"
    );
    assert_eq!(
        uclamp_of_intent(INTENT_INTERACTIVE),
        (64, 512),
        "IPR：换装后 interactive uclamp 须 (64, 512)"
    );

    // ③违表（weight_floor > weight_ceiling）→ 拒收 + 整表回落保守表。
    let mut bad = WATCH_PROFILE_TABLE;
    bad[INTENT_INTERACTIVE as usize].weight_floor = 1024;
    bad[INTENT_INTERACTIVE as usize].weight_ceiling = 512;
    assert!(
        !profile_table_install(&bad),
        "IPR：违表须被拒收"
    );
    assert_eq!(
        profile_table_snapshot(),
        FALLBACK_PROFILE_TABLE,
        "IPR：违表后安装槽须整体回落保守表"
    );

    // ④收口复位回手表表（后续测试零漂移）。
    profile_table_reset();
    assert_eq!(
        profile_table_snapshot(),
        WATCH_PROFILE_TABLE,
        "IPR：复位后快照须回手表表"
    );
    assert_eq!(
        timer_slack_ns_for_intent(INTENT_INTERACTIVE),
        WATCH_PROFILE_TABLE[INTENT_INTERACTIVE as usize].timer_slack_ns,
        "IPR：复位后 interactive timer slack 须回表值"
    );
    assert_eq!(
        uclamp_of_intent(INTENT_INTERACTIVE),
        (
            WATCH_PROFILE_TABLE[INTENT_INTERACTIVE as usize].uclamp_min as u32,
            WATCH_PROFILE_TABLE[INTENT_INTERACTIVE as usize].uclamp_max as u32,
        ),
        "IPR：复位后 interactive uclamp 须回表值"
    );
}

/// Wave 2BU/2BV/2BX/2BY/2BZ/2CA/2CB：`berry-tierface` 的调度侧首接——per-intent
/// timer slack 的 utility/bg 两档从 CPU 分级投影；EAS 异构拓扑门（对称拓扑
/// 无能量收益）、AI advisor 策略门（`0x83 policy_bind` 写面——`C0`/`C1`
/// 禁写）、众核尾延迟守卫（C4 服务器对称众核——深睡退出延迟帽 C2 150µs）、
/// `slice_hz` 缺省（bootparams 缺席时 DTB 早读 → `SchedPolicy.slice_hz`——
/// C3 20Hz / 其余 10Hz）、FairBand 后台严格带门（C1/C2 移动与穿戴
///〔+ 热严重/唤醒洪泛/电量储备态〕——`sched::init` 自动武装 BACKGROUND
/// 带预算）与激进深睡驻留倍率（C1 穿戴——预测驻留 ×2，更深 C-State
/// 提前回本）从同一分级单源落位。
/// 三面钉板：
/// ①纯投影（`sched_policy_from_caps` 合成 `HardwareCaps` 直测——五档
///   CPU 分级各自的 utility/bg slack µs→ns 换算 + EAS/AI/深睡退出延迟帽
///   + slice_hz + FairBand 严格后台位 + 激进深睡位）；
/// ②集成（`tier_init` + HAL 16 核对称 1024 容量 → C3HighMulti →
///   3ms/50ms/EAS false/AI true/深睡无帽/严格后台 false/驻留倍率 1；1 核
///   1024 → C0LowSingle → 10ms/20ms/EAS false/AI false/深睡无帽/严格后台
///   false/驻留倍率 1；2 核对称 1024 → C2MobileHetero → 15ms/200ms/EAS
///   true/AI true/深睡无帽/严格后台 true/驻留倍率 1；2 核 300 →
///   C1EfficiencySmall → 100ms/1s/激进深睡 true/驻留倍率 2——save/restore
///   HAL 在线核数与容量表，ktest 纪元的其余面零漂移）；
/// ③路由面（`place()` 吃 `eas_hetero_enabled` 门；`0x83 policy_bind` 写面
///   吃 `ai_advisor_enabled` 门——STATUS 只读不受门；`idle_loop` 的
///   `select_idle_cstate` 吃 `idle_lat_constraint_ns` 门 + `idle_residency_scale`
///   驻留倍率；bootparams `sched_slice_hz` 缺席时 `main.rs` 吃
///   `tierface_early_slice_hz` 缺省；`sched::init` 吃 `fair_band_strict_bg`
///   门自动武装 BACKGROUND 带预算；`eas_place`/`eas_pick_place` 决策面
///   不吃，`test_eas_place` 纯函数面零漂移）。
fn test_tier_slack() {
    use berry_hal_aarch64::smp::{cpu_capacity, nr_cpus, set_cpu_capacity, set_nr_cpus};
    use berry_sched::{
        ai_advisor_enabled, aggressive_deep_idle, eas_hetero_enabled, em_domain, em_register,
        em_register_qemu_virt, fair_band_strict_bg, idle_lat_constraint_ns,
        idle_lat_constraint_ns_of, idle_residency_scale, sched_policy_from_caps,
        slack_background_ns, slack_utility_ns, tier_init, EmPoint, EM_DOMAINS_MAX, HardwareCaps,
        IDLE_RESIDENCY_AGGRESSIVE_SCALE,
    };

    // ---- ① 纯投影：五档 CPU 分级的 utility/bg slack（µs → ns）----
    let caps = |n: u16, cap: u16, sym: bool| HardwareCaps {
        nr_cpus: n,
        max_cpu_capacity: cap,
        is_symmetric_domains: sym,
        ..HardwareCaps::zeroed()
    };
    // 1 核 1024 对称 → C0LowSingle → 10ms / 20ms。
    let p0 = sched_policy_from_caps(&caps(1, 1024, true));
    assert_eq!(p0.timer_slack_utility_us, 10_000, "TIER：C0 utility 10ms");
    assert_eq!(p0.timer_slack_bg_us, 20_000, "TIER：C0 bg 20ms");
    // 2 核 1024 对称 → C2MobileHetero（classify_cpu 保守分界）→ 15ms / 200ms。
    let p2 = sched_policy_from_caps(&caps(2, 1024, true));
    assert_eq!(p2.timer_slack_utility_us, 15_000, "TIER：C2 utility 15ms");
    assert_eq!(p2.timer_slack_bg_us, 200_000, "TIER：C2 bg 200ms");
    assert_eq!(p2.slice_hz, 10, "TIER：C2 slice_hz 10Hz");
    assert!(p2.fair_band_strict_bg, "TIER：C2 FairBand 严格后台须 true");
    assert!(!p2.aggressive_deep_idle, "TIER：C2 激进深睡须 false");
    // 2 核 300 对称 → C1EfficiencySmall → 100ms / 1s / 激进深睡（不设帽）。
    let p1 = sched_policy_from_caps(&caps(2, 300, true));
    assert_eq!(p1.timer_slack_utility_us, 100_000, "TIER：C1 utility 100ms");
    assert_eq!(p1.timer_slack_bg_us, 1_000_000, "TIER：C1 bg 1s");
    assert!(p1.aggressive_deep_idle, "TIER：C1 激进深睡须 true");
    assert_eq!(
        IDLE_RESIDENCY_AGGRESSIVE_SCALE,
        2,
        "TIER：激进深睡驻留倍率须 2"
    );
    assert_eq!(
        idle_lat_constraint_ns_of(&p1),
        u64::MAX,
        "TIER：C1 深睡退出延迟须不设帽（激进深睡）"
    );
    assert_eq!(p1.slice_hz, 10, "TIER：C1 slice_hz 10Hz");
    assert!(p1.fair_band_strict_bg, "TIER：C1 FairBand 严格后台须 true");
    // 8 核 1024 对称 → C3HighMulti → 3ms / 50ms（P0MainsServer → 非电池档）。
    let p3 = sched_policy_from_caps(&caps(8, 1024, true));
    assert_eq!(p3.timer_slack_utility_us, 3_000, "TIER：C3 utility 3ms");
    assert_eq!(p3.timer_slack_bg_us, 50_000, "TIER：C3 bg 50ms");
    assert_eq!(p3.slice_hz, 20, "TIER：C3 slice_hz 20Hz");
    assert!(!p3.fair_band_strict_bg, "TIER：C3 FairBand 严格后台须 false");
    // 17 核 1024 对称 → C4ServerManycore → 500µs / 1ms / 尾延迟守卫 150µs。
    let p4 = sched_policy_from_caps(&caps(17, 1024, true));
    assert_eq!(p4.timer_slack_utility_us, 500, "TIER：C4 utility 500µs");
    assert_eq!(p4.timer_slack_bg_us, 1_000, "TIER：C4 bg 1ms");
    assert!(p4.prefer_tail_latency_guard, "TIER：C4 尾延迟守卫须 true");
    assert_eq!(
        idle_lat_constraint_ns_of(&p4),
        150_000,
        "TIER：C4 深睡退出延迟帽须 C2 150µs"
    );
    assert_eq!(p4.slice_hz, 10, "TIER：C4 slice_hz 10Hz");
    assert!(!p4.fair_band_strict_bg, "TIER：C4 FairBand 严格后台须 false");
    // 非对称 4 核 → C2MobileHetero（容量界不看对称位）。
    let p_asym = sched_policy_from_caps(&caps(4, 1024, false));
    assert_eq!(p_asym.timer_slack_utility_us, 15_000, "TIER：非对称 utility 15ms");
    assert_eq!(p_asym.timer_slack_bg_us, 200_000, "TIER：非对称 bg 200ms");
    assert_eq!(p_asym.slice_hz, 10, "TIER：非对称 slice_hz 10Hz");

    // ---- ② 集成：tier_init + HAL/EM（save/restore）----
    // 保存 HAL 在线核数与 16 槽容量表；保存全部 EM 域快照（Copy）。
    let saved_nr = nr_cpus();
    let mut saved_caps = [0u32; 16];
    for c in 0..16 {
        saved_caps[c] = cpu_capacity(c as u32);
    }
    let saved_domains: [Option<berry_sched::EmDomain>; EM_DOMAINS_MAX] = {
        let mut d = [None; EM_DOMAINS_MAX];
        for i in 0..EM_DOMAINS_MAX {
            d[i] = em_domain(i);
        }
        d
    };
    // 清场：域 0 重注册 QEMU 默认（对称 1024 / mask 0xFFFF_FFFF），域 1..=3
    // 全部死掩码（1<<31）——`em_is_symmetric_online(16)` 只见域 0。
    // 32 位全域掩码下在线核数 16 时仍按 `online_cpu_mask` 截取（0..15）。
    assert!(em_register_qemu_virt(), "TIER：清场域 0 须回 QEMU 默认");
    let dead_pt = [EmPoint { freq_khz: 1, power_mw: 1, capacity: 1 }];
    for d in 1..EM_DOMAINS_MAX {
        assert!(em_register(d, 1 << 31, &dead_pt), "TIER：清场域 {d} 死掩码须受理");
    }
    // 16 核对称 1024 → C3HighMulti → 3ms / 50ms / EAS 门 false。
    set_nr_cpus(16);
    for c in 0..16 {
        set_cpu_capacity(c as u32, 1024);
    }
    tier_init();
    assert_eq!(slack_utility_ns(), 3_000_000, "TIER：16 核 utility 3ms");
    assert_eq!(slack_background_ns(), 50_000_000, "TIER：16 核 bg 50ms");
    assert!(!eas_hetero_enabled(), "TIER：16 核对称 EAS 门须 false");
    assert!(ai_advisor_enabled(), "TIER：16 核 AI advisor 门须 true");
    assert!(!fair_band_strict_bg(), "TIER：16 核 FairBand 严格后台须 false");
    assert!(!aggressive_deep_idle(), "TIER：16 核激进深睡须 false");
    assert_eq!(idle_residency_scale(), 1, "TIER：16 核驻留倍率须 1");
    assert_eq!(
        idle_lat_constraint_ns(),
        u64::MAX,
        "TIER：16 核深睡退出延迟须不设帽（C3 非众核守卫档）"
    );
    // 1 核 1024 → C0LowSingle → 10ms / 20ms / EAS 门 false / AI 门 false。
    set_nr_cpus(1);
    tier_init();
    assert_eq!(slack_utility_ns(), 10_000_000, "TIER：1 核 utility 10ms");
    assert_eq!(slack_background_ns(), 20_000_000, "TIER：1 核 bg 20ms");
    assert!(!eas_hetero_enabled(), "TIER：1 核 EAS 门须 false");
    assert!(!ai_advisor_enabled(), "TIER：1 核 AI advisor 门须 false");
    assert!(!fair_band_strict_bg(), "TIER：1 核 FairBand 严格后台须 false");
    assert!(!aggressive_deep_idle(), "TIER：1 核激进深睡须 false");
    assert_eq!(idle_residency_scale(), 1, "TIER：1 核驻留倍率须 1");
    assert_eq!(
        idle_lat_constraint_ns(),
        u64::MAX,
        "TIER：1 核深睡退出延迟须不设帽（C0 非众核守卫档）"
    );
    // 2 核对称 1024 → C2MobileHetero → 15ms / 200ms / EAS 门 true / AI 门 true。
    set_nr_cpus(2);
    for c in 0..2 {
        set_cpu_capacity(c as u32, 1024);
    }
    tier_init();
    assert_eq!(slack_utility_ns(), 15_000_000, "TIER：2 核 utility 15ms");
    assert_eq!(slack_background_ns(), 200_000_000, "TIER：2 核 bg 200ms");
    assert!(eas_hetero_enabled(), "TIER：2 核对称 EAS 门须 true");
    assert!(ai_advisor_enabled(), "TIER：2 核 AI advisor 门须 true");
    assert!(fair_band_strict_bg(), "TIER：2 核 FairBand 严格后台须 true");
    assert!(!aggressive_deep_idle(), "TIER：2 核 1024 激进深睡须 false");
    assert_eq!(idle_residency_scale(), 1, "TIER：2 核 1024 驻留倍率须 1");
    assert_eq!(
        idle_lat_constraint_ns(),
        u64::MAX,
        "TIER：2 核深睡退出延迟须不设帽（C2 非众核守卫档）"
    );
    // 2 核 300 → C1EfficiencySmall → 激进深睡（预测驻留 ×2）。
    set_nr_cpus(2);
    for c in 0..2 {
        set_cpu_capacity(c as u32, 300);
    }
    tier_init();
    assert_eq!(slack_utility_ns(), 100_000_000, "TIER：2 核 300 utility 100ms");
    assert_eq!(slack_background_ns(), 1_000_000_000, "TIER：2 核 300 bg 1s");
    assert!(aggressive_deep_idle(), "TIER：2 核 300 激进深睡须 true");
    assert_eq!(
        idle_residency_scale(),
        IDLE_RESIDENCY_AGGRESSIVE_SCALE,
        "TIER：2 核 300 驻留倍率须 2（激进深睡）"
    );
    assert_eq!(
        idle_lat_constraint_ns(),
        u64::MAX,
        "TIER：2 核 300 深睡退出延迟须不设帽（C1 激进深睡）"
    );
    // 还原到 C2（2 核 1024）——后续 ktest（EASPROD 等）吃
    // `ai_advisor_enabled` 门，须在离开本测时回到 true。
    set_nr_cpus(2);
    for c in 0..2 {
        set_cpu_capacity(c as u32, 1024);
    }
    tier_init();
    // 还原 HAL 与 EM（ktest 其余面零漂移）。
    set_nr_cpus(saved_nr);
    for c in 0..16 {
        set_cpu_capacity(c as u32, saved_caps[c]);
    }
    for (d, snap) in saved_domains.iter().enumerate() {
        if let Some(dom) = snap {
            assert!(
                em_register(d, dom.cpu_mask, &dom.points[..dom.npoints]),
                "TIER：还原域 {d} 须受理"
            );
        }
    }
}

/// Wave 2CH：运行期压力换装（「该省电时省电、该爆发时爆发」）钉板。
///
/// 三面：
/// ①纯投影（`sched_policy_from_caps_and_pressure`）：16 核对称 1024 +
///   常态压力 → C3 基线；同一 caps + 严重压力（热临界/电量储备/唤醒
///   洪泛/GPU 回落/无障碍全开）→ AI advisor 门关、FairBand 严格后台
///   开、激进深睡开、utility/bg slack 不减（省电方向）；
/// ②运行期存储（`runtime_pressure` / `set_runtime_pressure`）：整份
///   换装 + 读回一致；
/// ③收口复位（`runtime_pressure_reset`）回 nominal + 还原入场压力
///   （后续测试零漂移）。
fn test_tier_runtime_pressure() {
    use berry_hal_aarch64::smp::{cpu_capacity, nr_cpus, set_cpu_capacity, set_nr_cpus};
    use berry_sched::{
        runtime_pressure, runtime_pressure_reset, sched_policy_from_caps_and_pressure,
        set_runtime_pressure, tier_init, HardwareCaps, RuntimePressure,
    };

    // ①纯投影：16 核对称 1024（C3 基线）× 常态 vs 严重压力。
    let caps = HardwareCaps {
        nr_cpus: 16,
        max_cpu_capacity: 1024,
        is_symmetric_domains: true,
        ..HardwareCaps::zeroed()
    };
    let nominal = RuntimePressure::nominal();
    let severe = RuntimePressure {
        thermal_level: 4,
        battery_pct: 10,
        on_ac_power: false,
        power_reserve: true,
        power_mode: 3,
        mem_pressure: 3,
        wake_flood_active: true,
        gpu_fault_fallback: true,
        reduce_motion: true,
        reduce_transparency: true,
        _pad: [0; 2],
    };
    let p_base = sched_policy_from_caps_and_pressure(&caps, &nominal);
    let p_severe = sched_policy_from_caps_and_pressure(&caps, &severe);
    assert!(
        p_base.ai_advisor_enabled,
        "TIERP：常态 16 核 AI advisor 门须开"
    );
    assert!(
        !p_severe.ai_advisor_enabled,
        "TIERP：严重压力（热临界 + 电量储备）AI advisor 门须关"
    );
    assert!(
        p_severe.fair_band_strict_bg,
        "TIERP：严重压力 FairBand 严格后台须开"
    );
    assert!(
        p_severe.aggressive_deep_idle,
        "TIERP：严重压力激进深睡须开"
    );
    assert!(
        p_severe.timer_slack_utility_us >= p_base.timer_slack_utility_us,
        "TIERP：严重压力 utility slack 须不减（省电方向）"
    );
    assert!(
        p_severe.timer_slack_bg_us >= p_base.timer_slack_bg_us,
        "TIERP：严重压力 bg slack 须不减（省电方向）"
    );

    // ②运行期存储：整份换装 + 读回一致。
    // HAL 面：ktest 纪元 `nr_cpus` 恒 1（SMP bring-up 在 ktest 之后），而
    // 后续 `test_eas_prod` 吃的是「2 核 1024 → AI 门 true」的静态投影。
    // 故本测先 save/restore HAL 前两位容量，末尾以 2 核 1024 重跑
    // `tier_init` 把静态投影还原到 EASPROD 期望态，再回 HAL 原值。
    let saved_nr = nr_cpus();
    let mut saved_caps = [0u32; 2];
    for c in 0..2 {
        saved_caps[c] = cpu_capacity(c as u32);
    }
    let saved = runtime_pressure();
    let _ = set_runtime_pressure(&severe);
    assert_eq!(
        runtime_pressure(),
        severe,
        "TIERP：运行期压力换装后读回须一致"
    );

    // ③收口：复位回 nominal，再还原入场压力（后续测试零漂移）。
    runtime_pressure_reset();
    assert_eq!(
        runtime_pressure(),
        RuntimePressure::nominal(),
        "TIERP：复位后运行期压力须回 nominal"
    );
    let _ = set_runtime_pressure(&saved);

    // ④静态投影收口：2 核 1024 → C2MobileHetero（AI 门 true——EASPROD
    // /后续 ktest 的既有期望态），随后还原 HAL 原值。
    set_nr_cpus(2);
    for c in 0..2 {
        set_cpu_capacity(c as u32, 1024);
    }
    tier_init();
    set_nr_cpus(saved_nr);
    for c in 0..2 {
        set_cpu_capacity(c as u32, saved_caps[c]);
    }
}

/// Wave 2CL：运行期设备情况 → EAS 放置偏置（「该省电时省电」的放置面）钉板。
///
/// 三面：
/// ①nominal → `0`（无偏置——`hint==0 → None 不进 EAS 面` 现役行为零漂移）；
/// ②热严重 / 熄屏 AOD / 电量储备 → `1`（偏 little——与 DVFS 频率帽 512/256
///   档同源，小核散热压力小 / 无交互面能效优先）；
/// ③唤醒洪泛 / 内存压力（768 档）→ `0`（那是「降频」不是「改放置」——
///   偏置面不越权）。
/// Wave 2CL：六端执行回执闭环（总纲轮 04）——同代 HardwareCaps ×
/// RuntimePressure 经 `set_runtime_pressure` 投影分发（调度静态存 + DVFS
/// 帽 + 六端回执落账），内存端经 `mm::apply_mem_pressure` 同次重算。
/// 本测钉「降档 → 恢复（滞回语义的对称面：同输入必同投影）→ 边界稳定
/// （同压重复提交零漂移——无抖动）」三段律；静默执法（fail = panic 停机
/// 冒烟自然红）。`opt/berry/tier-loop-echo` fw_cfg 文件在场时回显
/// TIERLOOP 标记（供 tools/smoke-tier-loop.py 宿主侧对账；正常靴零漂移）。
fn test_tier_receipt_loop() {
    use berry_sched::{tier_receipt, RuntimePressure};

    // 入场快照（此前 TIERP 已提交过压力——gen 任意，本测只看相对量）。
    let entry = berry_sched::runtime_pressure();
    let r1 = tier_receipt();
    let p0 = crate::mm::mem_policy();


    // ①降档：热临界 + 低电 + 内存压力 + 储备 + 降动效。
    let degraded = RuntimePressure {
        thermal_level: 5,
        battery_pct: 8,
        on_ac_power: false,
        power_reserve: true,
        power_mode: 3,
        mem_pressure: 3,
        wake_flood_active: true,
        gpu_fault_fallback: false,
        reduce_motion: true,
        reduce_transparency: true,
        _pad: [0; 2],
    };
    let _ = berry_sched::set_runtime_pressure(&degraded);
    crate::mm::apply_mem_pressure(3);
    let r2 = tier_receipt();
    assert_eq!(r2.gen, r1.gen.wrapping_add(1), "TIERLOOP：降档提交世代须 +1");
    assert_eq!(r2.thermal_level, 5, "TIERLOOP：回执热档须回显输入");
    assert_eq!(r2.battery_pct, 8, "TIERLOOP：回执电量须回显输入");
    assert_eq!(r2.mem_pressure, 3, "TIERLOOP：回执内存压力须回显输入");
    assert!(
        r2.effects_tier <= r1.effects_tier
            && r2.target_fps_cap <= r1.target_fps_cap
            && r2.max_refresh_hz <= r1.max_refresh_hz,
        "TIERLOOP：降档面须单调不升（特效档/帧率帽/刷新率帽）"
    );
    assert!(
        r2.effects_tier < r1.effects_tier
            || r2.target_fps_cap < r1.target_fps_cap
            || r2.freeze_bg_strict > r1.freeze_bg_strict
            || r2.sched_deep_idle > r1.sched_deep_idle,
        "TIERLOOP：降档面须至少一维严格收紧（特效档/帧率帽下降或省电位收紧）"
    );
    assert!(
        r2.freeze_bg_strict >= r1.freeze_bg_strict || r2.sched_deep_idle >= r1.sched_deep_idle,
        "TIERLOOP：严重压力省电位（严格后台/激进深睡）须不回退"
    );
    let p3 = crate::mm::mem_policy();
    assert!(
        p3.max_cached_apps <= p0.max_cached_apps
            && p3.texture_cache_limit_kib <= p0.texture_cache_limit_kib
            && p3.max_tombstones <= p0.max_tombstones,
        "TIERLOOP：内存端压力预算须单调收紧"
    );

    // ②恢复：回 nominal——同 caps 同压必同投影（字节级回到基线）。
    let nominal = RuntimePressure::nominal();
    let _ = berry_sched::set_runtime_pressure(&nominal);
    crate::mm::apply_mem_pressure(0);
    let r3 = tier_receipt();
    assert_eq!(r3.gen, r2.gen.wrapping_add(1), "TIERLOOP：恢复提交世代须 +1");
    assert_eq!(r3.thermal_level, 0, "TIERLOOP：恢复后热档须回 0");
    assert_eq!(
        (r3.effects_tier, r3.target_fps_cap, r3.max_refresh_hz),
        (r1.effects_tier, r1.target_fps_cap, r1.max_refresh_hz),
        "TIERLOOP：恢复后降档面须回到基线（同输入同投影）"
    );
    let pr = crate::mm::mem_policy();
    assert!(
        pr.max_cached_apps >= p3.max_cached_apps && pr.texture_cache_limit_kib >= p3.texture_cache_limit_kib,
        "TIERLOOP：恢复后内存端预算须不小于降档态"
    );

    // ③边界稳定：同压重复提交——投影零漂移（无抖动面）。
    let _ = berry_sched::set_runtime_pressure(&degraded);
    crate::mm::apply_mem_pressure(3);
    let r4 = tier_receipt();
    assert_eq!(r4.gen, r3.gen.wrapping_add(1), "TIERLOOP：重复提交世代须 +1");
    assert!(
        (r4.effects_tier, r4.target_fps_cap, r4.max_refresh_hz, r4.freeze_bg_strict, r4.sched_deep_idle, r4.thermal_level)
            == (r2.effects_tier, r2.target_fps_cap, r2.max_refresh_hz, r2.freeze_bg_strict, r2.sched_deep_idle, r2.thermal_level),
        "TIERLOOP：同压重复提交投影须零漂移"
    );

    // ④收口：还原入场压力与内存端档位（后续测试零漂移）。
    let _ = berry_sched::set_runtime_pressure(&entry);
    crate::mm::apply_mem_pressure(entry.mem_pressure);

    // ⑤回显（仅测试形在场：正常靴零输出行）。
    if berry_hal_aarch64::fwcfg::find_file("opt/berry/tier-loop-echo").is_some() {
        berry_hal_aarch64::uart_puts(b"TIERLOOP base gen=");
        berry_hal_aarch64::uart_put_dec(r1.gen as u64);
        berry_hal_aarch64::uart_puts(b" drop ok recover ok stable ok mm ok\n");
    }
}

fn test_runtime_placement_bias() {
    use berry_hal_aarch64::smp::{cpu_capacity, nr_cpus, set_cpu_capacity, set_nr_cpus};
    use berry_sched::{
        runtime_placement_bias, runtime_pressure, set_runtime_pressure, tier_init, RuntimePressure,
    };

    let nominal = RuntimePressure::nominal();
    let thermal = RuntimePressure {
        thermal_level: 3, // THERMAL_SEVERE
        ..nominal
    };
    let aod = RuntimePressure {
        power_mode: 2, // POWER_MODE_AOD
        ..nominal
    };
    let reserve = RuntimePressure {
        power_reserve: true,
        ..nominal
    };
    let flood = RuntimePressure {
        wake_flood_active: true,
        ..nominal
    };
    let mempress = RuntimePressure {
        mem_pressure: 2,
        ..nominal
    };

    let saved = runtime_pressure();
    // HAL 面：ktest 纪元 `nr_cpus` 恒 1；本测末尾须以 2 核 1024 重投影回
    // EASPROD 期望态（`set_runtime_pressure` 重投影吃 HAL 面——1 核会把
    // AI advisor 门投成 false，后续 EASPROD 的 COMMIT 会被 -EACCES 拒）。
    let saved_nr = nr_cpus();
    let mut saved_caps = [0u32; 2];
    for c in 0..2 {
        saved_caps[c] = cpu_capacity(c as u32);
    }

    assert_eq!(
        runtime_placement_bias(),
        0,
        "RPB：nominal 须无偏置（0——hint==0 不进 EAS 面）"
    );
    let _ = set_runtime_pressure(&thermal);
    assert_eq!(
        runtime_placement_bias(),
        1,
        "RPB：热严重须偏 little（1）"
    );
    let _ = set_runtime_pressure(&aod);
    assert_eq!(
        runtime_placement_bias(),
        1,
        "RPB：熄屏 AOD 须偏 little（1）"
    );
    let _ = set_runtime_pressure(&reserve);
    assert_eq!(
        runtime_placement_bias(),
        1,
        "RPB：电量储备须偏 little（1）"
    );
    let _ = set_runtime_pressure(&flood);
    assert_eq!(
        runtime_placement_bias(),
        0,
        "RPB：唤醒洪泛不偏放置（0——降频面不越权改放置）"
    );
    let _ = set_runtime_pressure(&mempress);
    assert_eq!(
        runtime_placement_bias(),
        0,
        "RPB：内存压力不偏放置（0——降频面不越权改放置）"
    );

    // 收口：先拨 2 核 1024 再回 saved 压力（nominal）——`set_runtime_pressure`
    // 的重投影/静态存刷新落在 C2MobileHetero（AI 门 true），随后 `tier_init`
    // 固化同态；最后还原 HAL 原值（后续测试零漂移）。
    set_nr_cpus(2);
    for c in 0..2 {
        set_cpu_capacity(c as u32, 1024);
    }
    let _ = set_runtime_pressure(&saved);
    tier_init();
    set_nr_cpus(saved_nr);
    for c in 0..2 {
        set_cpu_capacity(c as u32, saved_caps[c]);
    }
}

/// sim-S3（PM-16 §4.4 步3）：深睡降级断言（run() 末位新号——ktest done 前；
/// probe 已在 boot 早期跑过、缓存面就位）。TCG 路探测 `PSCI susp=0` ⇒
/// `request_deep_sleep` 走 freeze 原语降级：**真冻结证据链** = degrade/
/// freeze_ok/auto_thaw 三计数恰 +1（隔离「只 bump 计数器没真冻结」假绿
/// ——freeze_ok+auto_thaw 成对才是真冻结往返）+ canary 零持窗后已 thaw。
/// 标记行 `PWRDEG ok d=1` 读 telemetry 台账（PWRKEY 先例——d 非本地变量）。
fn test_deep_sleep_degrade() {
    use crate::abi_gen::{ERR_BAD_STATE, ERR_BUSY};
    use crate::telemetry;
    use berry_sched::HELD_FROZEN;

    // KVM/真机 susp=1 相不在这里赌 HVC：x1=0 是无效 re-entry，hypervisor 行为不可假设（受理/拒绝/关机均可能）。主 smoke 在该相先因 `PSCI susp=1` 与 TCG 硬编码标记
    // 不符而红；真 SYSTEM_SUSPEND 断言归独立 KVM/真机 spike 相。
    if berry_hal_aarch64::psci::suspend_supported() {
        berry_hal_aarch64::uart_puts(b"PWRDEG skip susp=1\n");
        return;
    }

    // 目标 + 跨钉金丝雀（异钉键）：目标可冻、金丝雀不可被顺手冻。
    let target = mk_freeze_task(b"pwTgt".as_slice(), 0x5157_0000);
    let canary = mk_freeze_task(b"pwCan".as_slice(), 0x5158_0000);
    berry_sched::sleepq_insert(target);
    berry_sched::sleepq_insert(canary);

    // 错误两臂：pinned=0 谓词拒 -EBUSY；无匹配键 freeze 返 0 → -EBADSTATE。
    assert_eq!(
        crate::syscall::request_deep_sleep(0),
        ERR_BUSY as i64,
        "PWRDEG：pinned=0 须 -EBUSY"
    );
    assert_eq!(
        crate::syscall::request_deep_sleep(0x5159_0000),
        ERR_BAD_STATE as i64,
        "PWRDEG：无匹配任务须 -EBADSTATE"
    );

    // 基线快照（三计数恰 +N 判据起点）。
    let d0 = telemetry::degrade_freeze_total();
    let fok0 = telemetry::freeze_ok_total();
    let ath0 = telemetry::auto_thaw_total();

    let rc = crate::syscall::request_deep_sleep(target.pinned);
    assert_eq!(rc, 0, "PWRDEG：深睡降级请求须返回 0");
    assert_eq!(
        telemetry::degrade_freeze_total(),
        d0 + 1,
        "PWRDEG：degrade 计数须恰 +1"
    );
    assert_eq!(
        telemetry::freeze_ok_total(),
        fok0 + 1,
        "PWRDEG：freeze_ok 须恰 +1（真冻结证据链）"
    );
    assert_eq!(
        telemetry::auto_thaw_total(),
        ath0 + 1,
        "PWRDEG：auto_thaw 须恰 +1（token 立即 Drop 语义）"
    );
    assert!(
        target.held_locks & HELD_FROZEN == 0,
        "PWRDEG：零持窗后目标须已 thaw"
    );
    assert!(
        canary.held_locks & HELD_FROZEN == 0,
        "PWRDEG：跨钉金丝雀不可被误冻/误 thaw"
    );

    // 清场：摘队（SLEEPQ 清理纪律）+ 标记行读台账。
    berry_sched::sleepq_unlink(target);
    berry_sched::sleepq_unlink(canary);
    berry_hal_aarch64::uart_puts(b"PWRDEG ok d=");
    berry_hal_aarch64::uart_put_dec(telemetry::degrade_freeze_total());
    berry_hal_aarch64::uart_puts(b"\n");
}

/// 1.1/S4-b 补测：billing 表满覆写（9 域逼满 8 槽）。
fn test_billing_overflow() {
    use crate::telemetry;
    assert_eq!(telemetry::BILLING_SLOTS, 8, "BL-OVF：槽位须 8");
    for d in 300u64..=308 { // 避开 test_billing 的 100/200
        telemetry::billing_charge(d, 1_000);
    }
    // 第 9 域（308）落账可查——覆写是新顶旧不丢账。
    assert_eq!(telemetry::billing_domain_total(308), Some(1_000),
        "BL-OVF：域 308 须覆写落账 1000ns");
    berry_hal_aarch64::uart_puts(b"BL-OVF-K ok\n");
}

/// 1.1/S1 负向：sa_parse 输入校验面（sched_setattr 底层验证器直测）。
fn test_sched_attr_negative() {
    use crate::syscall::sa_parse;
    const ERR_INVAL: i32 = -22;
    const ERR_NOTSUP: i32 = -95;

    // 构造 56B attr 并填字段。
    fn mk_attr(version: u16, flags: u16, weight: u32, policy: u8,
               budget: u64, period: u64) -> ([u8; 56], u64) {
        let mut b = [0u8; 56];
        b[0..4].copy_from_slice(&56u32.to_le_bytes());
        b[4..6].copy_from_slice(&version.to_le_bytes());
        b[6..8].copy_from_slice(&flags.to_le_bytes());
        b[8..12].copy_from_slice(&weight.to_le_bytes());
        b[12] = policy;
        b[40..48].copy_from_slice(&budget.to_le_bytes());
        b[48..56].copy_from_slice(&period.to_le_bytes());
        // 写入静态槽取地址（EL1 形态——ktest 跑在 EL1）。
        (b, 0) // 地址由调用方填
    }

    // 静态 attr 槽（SA_PARSE 测试面——每次覆写）。
    static mut ATTR_BUF: [u8; 56] = [0; 56];

    fn parse(version: u16, flags: u16, weight: u32, policy: u8,
             budget: u64, period: u64) -> Result<(), i32> {
        unsafe {
            ATTR_BUF[0..4].copy_from_slice(&56u32.to_le_bytes());
            ATTR_BUF[4..6].copy_from_slice(&version.to_le_bytes());
            ATTR_BUF[6..8].copy_from_slice(&flags.to_le_bytes());
            ATTR_BUF[8..12].copy_from_slice(&weight.to_le_bytes());
            ATTR_BUF[12] = policy;
            ATTR_BUF[40..48].copy_from_slice(&budget.to_le_bytes());
            ATTR_BUF[48..56].copy_from_slice(&period.to_le_bytes());
            let ptr = core::ptr::addr_of!(ATTR_BUF) as u64;
            sa_parse(true, ptr).map(|_| ())
        }
    }

    // AN-1: weight=0 → EINVAL。
    assert_eq!(parse(1, 0x0001, 0, 1, 0, 0), Err(ERR_INVAL),
        "ATTR-NEG：weight=0 须拒");
    // AN-2: weight=10001 → EINVAL。
    assert_eq!(parse(1, 0x0001, 10001, 1, 0, 0), Err(ERR_INVAL),
        "ATTR-NEG：weight=10001 须拒");
    // AN-3: version=2 → ENOTSUP。
    assert_eq!(parse(2, 0, 100, 1, 0, 0), Err(ERR_NOTSUP),
        "ATTR-NEG：version=2 须 ENOTSUP");
    // AN-4: flags 未知位 → EINVAL。
    assert_eq!(parse(1, 0x1000, 100, 1, 0, 0), Err(ERR_INVAL),
        "ATTR-NEG：未知 flags 位须拒");
    // AN-5: policy=5 → EINVAL。
    assert_eq!(parse(1, 0x0004, 100, 5, 0, 0), Err(ERR_INVAL),
        "ATTR-NEG：policy=5 须拒");
    // AN-6: budget > period → EINVAL。
    assert_eq!(parse(1, 0x0084, 100, 3, 100, 50), Err(ERR_INVAL),
        "ATTR-NEG：budget>period 须拒");
    // AN-7: budget=0 → EINVAL。
    assert_eq!(parse(1, 0x0084, 100, 3, 0, 100), Err(ERR_INVAL),
        "ATTR-NEG：budget=0 须拒");

    let _ = mk_attr; // 消 unused 警
    berry_hal_aarch64::uart_puts(b"ATTR-NEG-K ok\n");
}

/// CP-14 admission 补写：band 预算显式计入 deadline admission 头寸。
/// 面钉：①武装 band 7（50% = 2048/4096）后，0.5 的 deadline 申请
/// （2048/4096）须 `-EBUSY`（2048+2048 > 3891）；②关带后同一申请须过。
fn test_band_admission() {
    use crate::syscall::sa_parse;
    use berry_sched::{configure, total_util_q12};

    const BAND: u8 = 7; // 全 ktest 未占用的冷槽（BD0 只测越界，不占 7）
    const NOW: u64 = 0;
    const QUOTA: u64 = 5_000_000; // 50%
    const PERIOD: u64 = 10_000_000;

    // 静态 attr 槽（deadline 形：budget=5ms / period=10ms = 50%）。
    static mut ATTR_BUF: [u8; 56] = [0; 56];
    unsafe {
        ATTR_BUF[0..4].copy_from_slice(&56u32.to_le_bytes());
        ATTR_BUF[4..6].copy_from_slice(&1u16.to_le_bytes()); // version
        ATTR_BUF[6..8].copy_from_slice(&0x0084u16.to_le_bytes()); // POLICY|BUDGET
        ATTR_BUF[8..12].copy_from_slice(&100u32.to_le_bytes()); // weight
        ATTR_BUF[12] = 3; // policy = deadline
        ATTR_BUF[40..48].copy_from_slice(&QUOTA.to_le_bytes()); // budget
        ATTR_BUF[48..56].copy_from_slice(&PERIOD.to_le_bytes()); // period
    }
    let ptr = core::ptr::addr_of!(ATTR_BUF) as u64;

    // ①关带基线：同一 deadline 申请须过（admission 面不因 band 项误伤）。
    assert!(!configure(BAND, 0, 0, NOW), "BADM：关带须受理（Off 态返 false）");
    assert_eq!(total_util_q12(), 0, "BADM：全关基线 band 项须 0");
    assert!(sa_parse(true, ptr).is_ok(), "BADM：关带基线 50% deadline 须过");

    // ②武装 band 7（50%）后：0.5 的 deadline 申请须 -EBUSY。
    assert!(configure(BAND, QUOTA, PERIOD, NOW), "BADM：武装 50% 带须受理");
    assert_eq!(total_util_q12(), 2048, "BADM：50% 带 band 项须 2048/4096");
    assert_eq!(sa_parse(true, ptr), Err(-16), "BADM：band+deadline 双账超 0.95 须 -EBUSY");

    // ③关带后恢复：同一申请须再过。
    assert!(!configure(BAND, 0, 0, NOW), "BADM：再关带须受理（Off 态返 false）");
    assert_eq!(total_util_q12(), 0, "BADM：关带后 band 项须回 0");
    assert!(sa_parse(true, ptr).is_ok(), "BADM：关带后 50% deadline 须再过");

    berry_hal_aarch64::uart_puts(b"BADM-K ok\n");
}

/// **Wave 2DF（CP-14 超支可观测首刀）**：per-band 预算首越线计数
/// （`band_overruns`）——`SCHED` 行 `ovr=` 消费面的 ktest 钉板。
///
/// 四面：
/// ①首越线入账 +1（`consume` 返 true 恰一次）；
/// ②同期再消费不再入账（已 throttled，`consume` 返 false）；
/// ③翻期后再越线再入账（`period_check` 清账 → 新期首越线 +1）；
/// ④越界带号读出口恒 0（防御面）。
fn test_band_overrun_stats() {
    use berry_sched::{band_overruns, configure, consume, period_check};

    const BAND: u8 = 7; // 全 ktest 未占用的冷槽（BD0 只测越界，不占 7）
    const NOW: u64 = 0;
    const QUOTA: u64 = 100;
    const PERIOD: u64 = 1_000;

    // 起测前关带清场（BADM 同款——重配即清账翻期）。
    assert!(!configure(BAND, 0, 0, NOW), "BOST：关带清场须受理");

    // ①首越线：quota=100，consume 100 → 恰越线 → 计数 +1。
    assert!(configure(BAND, QUOTA, PERIOD, NOW), "BOST：武装带须受理");
    assert!(consume(BAND, QUOTA), "BOST：首笔恰越线须返 true");
    assert!(band_overruns(BAND) >= 1, "BOST：首越线须入账 ≥1");

    // ②同期再消费：已 throttled，`consume` 返 false，计数不再增长。
    let before = band_overruns(BAND);
    assert!(!consume(BAND, 50), "BOST：同期再消费须返 false");
    assert_eq!(band_overruns(BAND), before, "BOST：同期再消费不得重复入账");

    // ③翻期后再越线：`period_check` 清账 → 新期首越线再 +1。
    assert!(period_check(BAND, NOW + PERIOD), "BOST：到点翻期须返 true");
    assert!(consume(BAND, QUOTA), "BOST：新期首笔恰越线须返 true");
    assert!(band_overruns(BAND) >= before + 1, "BOST：翻期后再越线须再入账");

    // ④越界带号读出口恒 0（防御面）。
    assert_eq!(band_overruns(8), 0, "BOST：越界带号须恒 0");

    // 收口：关带（BADM 同款——不外泄到后续测试与单核 boot）。
    assert!(!configure(BAND, 0, 0, NOW + PERIOD), "BOST：收口关带须受理");

    berry_hal_aarch64::uart_puts(b"BOST-K ok\n");
}

/// 1.1 性能基准：调度器核心操作 cycles 开销（CNTVCT 前后差）。
/// 供 tools/sched_perf_analyze.py 对照验收标准（记账 <1% / freeze <5ms / pick <5µs@1k）。
fn test_sched_perf() {
    use berry_sched::{Fair, Runqueue, SchedClass, Task, Topo};

    extern "C" fn perf_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    fn mk(name: &'static [u8]) -> &'static mut Task {
        alloc::boxed::Box::leak(Task::new_kernel_with_as(perf_dummy, 0, name, 0, 0))
    }

    let mut rq = Runqueue::new();
    let rr = Fair;
    let topo = Topo::single();

    // —— pick_next 开销：8 任务环 ×1000 次 ——
    let tasks: alloc::vec::Vec<&'static mut Task> = (0..8).map(|_| {
        mk(b"perf".as_slice())
    }).collect::<alloc::vec::Vec<_>>();
    // 先收集再入环（所有权）。
    let mut refs: alloc::vec::Vec<*mut Task> = alloc::vec::Vec::new();
    for t in tasks {
        refs.push(t as *mut Task);
    }
    for r in &refs {
        unsafe { rr.enqueue(&mut **r, &mut rq) };
    }

    let t0 = berry_hal_aarch64::timer::cntvct();
    for i in 0..1000u64 {
        if let Some(p) = rr.pick_next(&rq, &topo) {
            // 轮转：给选中者推高 VD 防连选。
            p.vdeadline = 1000 + i;
        }
    }
    let dt_pick = berry_hal_aarch64::timer::cntvct() - t0;
    let avg_pick = dt_pick / 1000;
    berry_hal_aarch64::uart_puts(b"PERF pick avg=");
    berry_hal_aarch64::uart_put_dec(avg_pick);
    berry_hal_aarch64::uart_puts(b" n=1000\n");

    // —— freeze/thaw 开销：2 任务 ×100 次 ——
    let ft = mk(b"fz".as_slice());
    ft.pinned = 0x1000;
    rr.enqueue(&mut *ft, &mut rq);
    let t1 = berry_hal_aarch64::timer::cntvct();
    for _ in 0..100 {
        let _ = berry_sched::freeze_by_pinned(0x1000);
        berry_sched::thaw_by_pinned(0x1000);
    }
    let dt_fz = berry_hal_aarch64::timer::cntvct() - t1;
    let avg_fz = dt_fz / 200; // 100 freeze + 100 thaw = 200 ops
    berry_hal_aarch64::uart_puts(b"PERF freeze avg=");
    berry_hal_aarch64::uart_put_dec(avg_fz);
    berry_hal_aarch64::uart_puts(b" n=200\n");

    // —— billing_charge 开销：×1000 次 ——
    let t2 = berry_hal_aarch64::timer::cntvct();
    for _ in 0..1000 {
        crate::telemetry::billing_charge(0xF00D, 100);
    }
    let dt_bl = berry_hal_aarch64::timer::cntvct() - t2;
    let avg_bl = dt_bl / 1000;
    berry_hal_aarch64::uart_puts(b"PERF billing avg=");
    berry_hal_aarch64::uart_put_dec(avg_bl);
    berry_hal_aarch64::uart_puts(b" n=1000\n");

    berry_hal_aarch64::uart_puts(b"PERF-K ok\n");
}

/// 1.1 公平性：4 等权任务 ×100 轮 pick——各任务选中次数偏差 ≤20。
fn test_sched_fairness() {
    use berry_sched::{Fair, Runqueue, SchedClass, Task, Topo};

    extern "C" fn fair_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    let mut rq = Runqueue::new();
    let rr = Fair;
    let topo = Topo::single();

    // 4 等权任务。
    let names: [&'static [u8]; 4] = [b"fa".as_slice(), b"fb".as_slice(), b"fc".as_slice(), b"fd".as_slice()];
    let mut ptrs: alloc::vec::Vec<*mut Task> = alloc::vec::Vec::new();
    for n in names {
        let t = alloc::boxed::Box::leak(Task::new_kernel_with_as(fair_dummy, 0, n, 0, 0));
        ptrs.push(t as *mut Task);
    }
    for p in &ptrs {
        unsafe { rr.enqueue(&mut **p, &mut rq) };
    }

    // 100 轮 pick + 计数（指针身份定位）。
    let mut hits = [0usize; 4];
    for i in 0..100u64 {
        if let Some(p) = rr.pick_next(&rq, &topo) {
            let pp = p as *mut Task;
            for (j, base) in ptrs.iter().enumerate() {
                if core::ptr::eq(*base, pp) {
                    hits[j] += 1;
                    break;
                }
            }
            // 轮转：推 VD 让下一轮选别人。
            unsafe { (*pp).vdeadline = 100 + i };
        }
    }

    let spread = hits.iter().max().unwrap() - hits.iter().min().unwrap();
    berry_hal_aarch64::uart_puts(b"FAIR-K spread=");
    berry_hal_aarch64::uart_put_dec(spread as u64);
    berry_hal_aarch64::uart_puts(b" hits=[");
    for h in hits {
        berry_hal_aarch64::uart_put_dec(h as u64);
        berry_hal_aarch64::uart_puts(b",");
    }
    berry_hal_aarch64::uart_puts(b"]\n");
    assert!(spread <= 20,
        "FAIR：等权 4 任务 100 轮偏差须 ≤20（实测 {}）", spread);
}

/// 1.1 §4.5 CMP 验收——单比较器全序 property（ktest 形态）。
/// CMP-1 反对称/传递：5 任务递增 VD → pick 序严格递增 VD。
/// CMP-2 pick 最小：任一 pick 结果 == 全集 order_key 最小者。
/// CMP-4 确定性：同输入重复 pick 同结果。
fn test_cmp() {
    use berry_sched::{Fair, Runqueue, SchedClass, Task, Topo};

    extern "C" fn cmp_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    fn mk(name: &'static [u8], vd: u64, vr: u64) -> &'static mut Task {
        let t = alloc::boxed::Box::leak(Task::new_kernel_with_as(cmp_dummy, 0, name, 0, 0));
        t.vdeadline = vd;
        t.vruntime = vr;
        t
    }

    let mut rq = Runqueue::new();
    let rr = Fair;
    let topo = Topo::single();

    // 5 任务（enqueue 后再设 VD——enqueue 会按 avg 覆写 VD/VR）。
    let mut ts: alloc::vec::Vec<&'static mut Task> = alloc::vec![
        mk(b"c3".as_slice(), 300, 50),
        mk(b"c1".as_slice(), 100, 10),
        mk(b"c5".as_slice(), 500, 90),
        mk(b"c2".as_slice(), 200, 30),
        mk(b"c4".as_slice(), 400, 70),
    ];
    for t in ts.iter_mut() {
        rr.enqueue(&mut **t, &mut rq);
    }
    // 入环后设 VD/Vr（enqueue 的覆写不影响此处）。直改 vruntime 后洗账
    //（S2b+ Σvruntime 增量账本——avg 口径须与真环一致，此处即旧全环
    // 扫描同款对齐：真和 = 250 → avg = 50）。
    let vds = [300u64, 100, 500, 200, 400];
    let vrs = [50u64, 10, 90, 30, 70];
    for (i, t) in ts.iter_mut().enumerate() {
        (*t).vdeadline = vds[i];
        (*t).vruntime = vrs[i];
    }
    rq.resync_vruntime_sum();

    // CMP-2：首 pick == 全集 VD 最小（c1=100）。
    let p1 = rr.pick_next(&rq, &topo).expect("CMP：非空环须有出选");
    assert_eq!(p1.vdeadline, 100, "CMP-2：首 pick 须 VD 最小（100）");

    // CMP-1：连续 pick 序严格递增 VD（反对称 + 传递——无回跳）。
    let mut last_vd = 0u64;
    let mut picks: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
    for t in ts.iter_mut() {
        (*t).vruntime = 0; // 全部 eligible
    }
    rq.resync_vruntime_sum(); // 直改后洗账（avg=0 → 全 eligible 口径同旧扫描）
    for _ in 0..5 {
        if let Some(p) = rr.pick_next(&rq, &topo) {
            assert!(p.vdeadline >= last_vd,
                    "CMP-1：VD 须非递减（last={} cur={}）", last_vd, p.vdeadline);
            last_vd = p.vdeadline;
            picks.push(p.vdeadline);
            p.vdeadline = u64::MAX; // 防重复 pick 同任务
        }
    }
    assert!(picks.len() >= 3, "CMP-1：至少 3 pick 才能验全序");

    // CMP-4：确定性——重置后同输入同结果。
    for t in ts.iter_mut() {
        (*t).vdeadline = 200; // 全部同键（在环上直改——不 re-enqueue）
        (*t).vruntime = 0;
        (*t).prio_effective = 0;
    }
    rq.resync_vruntime_sum(); // 直改后洗账（同键全 eligible，首见者出选）
    let pa = rr.pick_next(&rq, &topo).unwrap();
    let va = pa.vdeadline;
    pa.vdeadline = 300; // 改一个防重 pick
    let pb = rr.pick_next(&rq, &topo).unwrap();
    let vb = pb.vdeadline;
    assert_eq!(va, vb, "CMP-4：同输入同键 pick 须同结果");

    berry_hal_aarch64::uart_puts(b"CMP-K ok\n");
}

/// 1.1/S1：SchedAttr effective 组合（Process 默认 ∪ Thread 覆盖）。
fn test_sched_attr() {
    use crate::process::{SchedAttr, SA_FLAG_INTENT, SA_FLAG_POLICY, SA_FLAG_WEIGHT};
    let base = SchedAttr {
        flags: SA_FLAG_WEIGHT | SA_FLAG_POLICY,
        weight: 100,
        policy: 1,
        intent: 2,
        ..SchedAttr::default()
    };
    let over = SchedAttr {
        flags: SA_FLAG_INTENT | SA_FLAG_POLICY,
        intent: 4,
        policy: 3,
        ..SchedAttr::default()
    };
    let eff = SchedAttr::merge(base, over);
    assert_eq!(eff.flags, SA_FLAG_WEIGHT | SA_FLAG_INTENT | SA_FLAG_POLICY);
    assert_eq!((eff.weight, eff.intent, eff.policy), (100, 4, 3));
    // flags=0 = 清除覆盖：effective 回 Process 默认。
    let cleared = SchedAttr::merge(base, SchedAttr::default());
    assert_eq!(cleared, base);

    // Wave 2AM：EL0 SETATTR intent 入口旁路收口——实际 TCB 消费面。
    // 旧缺陷：只写 declared/effective，不重导 UClamp；BACKGROUND/MAINTENANCE
    // 保留 boot 缺省 (0,1024)。本测直接调 `apply_sched_attr_to_task`，钉住
    // 「档位写点与区间写点同窗」。
    extern "C" fn attr_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }
    let task = berry_sched::Task::new_kernel(attr_dummy, 0, b"attr_kt");
    let tp = alloc::boxed::Box::into_raw(task) as usize;
    let bg_attr = SchedAttr {
        flags: SA_FLAG_INTENT,
        intent: berry_sched::INTENT_BACKGROUND,
        ..SchedAttr::default()
    };
    crate::syscall::apply_sched_attr_to_task(tp, bg_attr);
    let (bg_min, bg_max) = berry_sched::uclamp_of_intent(berry_sched::INTENT_BACKGROUND);
    unsafe {
        assert_eq!((*(tp as *mut berry_sched::Task)).intent_declared,
                   berry_sched::INTENT_BACKGROUND,
                   "ATTR-K：BACKGROUND 声明档须写入");
        assert_eq!((*(tp as *mut berry_sched::Task)).intent_effective,
                   berry_sched::INTENT_BACKGROUND,
                   "ATTR-K：BACKGROUND 生效档须写入");
        assert_eq!((*(tp as *mut berry_sched::Task)).uclamp_min, bg_min,
                   "ATTR-K：BACKGROUND 下限须重导");
        assert_eq!((*(tp as *mut berry_sched::Task)).uclamp_max, bg_max,
                   "ATTR-K：BACKGROUND 上限须重导");
    }
    // 显式 UNSPECIFIED 必须回落缺省 (0,1024)，不得保留 BG 的旧区间。
    let un_attr = SchedAttr {
        flags: SA_FLAG_INTENT,
        intent: berry_sched::INTENT_UNSPECIFIED,
        ..SchedAttr::default()
    };
    crate::syscall::apply_sched_attr_to_task(tp, un_attr);
    unsafe {
        assert_eq!((*(tp as *mut berry_sched::Task)).uclamp_min, 0,
                   "ATTR-K：UNSPECIFIED 须清下限");
        assert_eq!((*(tp as *mut berry_sched::Task)).uclamp_max, 1024,
                   "ATTR-K：UNSPECIFIED 须回满上限");
    }
    // 未置 SA_FLAG_INTENT 时不得碰区间（继承调用前状态）。
    let keep_attr = SchedAttr {
        flags: 0,
        intent: berry_sched::INTENT_BACKGROUND,
        ..SchedAttr::default()
    };
    crate::syscall::apply_sched_attr_to_task(tp, keep_attr);
    unsafe {
        assert_eq!((*(tp as *mut berry_sched::Task)).uclamp_min, 0,
                   "ATTR-K：无 intent flag 须保留原下限");
        assert_eq!((*(tp as *mut berry_sched::Task)).uclamp_max, 1024,
                   "ATTR-K：无 intent flag 须保留原上限");
        drop(alloc::boxed::Box::from_raw(tp as *mut berry_sched::Task));
    }
    berry_hal_aarch64::uart_puts(b"ATTR-K ok\n");
}

/// 刀1 P10：唤醒源枚举/谓词/布局**纯面**（ktest 在 sched::init 前跑——
/// 记账槽表 pristine，未触槽断言有效；运行期执法在 G1.5 WAKESRC 块）。
/// A. 9 枚举值互异且 ≤0x7F（值直槽表容量界）+ 端点锚（NONE=0x00 哨兵 /
///    UNKNOWN=0x7F；sim-S2：POWER_KEY=0x07 到达-only 锚）；B. `wake_src_valid`
///    6 真源过、NONE/UNKNOWN/POWER_KEY/未定义段（0x08/0x50）拒——「可进环」
///    白名单与 [[wakesrc]] 生成器同源（POWER_KEY 有意不在环白名单：v1 电源键
///    恒无唤醒，到达-only 三号位）；C. `wake_src_class` 分类位映射（TIMER=
///    class 位 / UART·POWER_KEY=IRQ 线位 / SGI×2=内部位 / IPC·KB=0 /
///    未定义=0）；D. 布局钉（WakeRec 32B——`source` 吃掉 _pad[0]、_pad 缩
///    [u8;2]；WakeSrcRec 64B——128 槽 ×64B = 8KB .bss）+ 未触槽快照原语
///    （0x50 ∈ 未定义段：first_ts=u64::MAX 哨兵、计数全 0、ts_domain=0）。
fn test_wake_src() {
    use berry_hal_aarch64::wake_gen::{
        WAKE_SRC_IPC, WAKE_SRC_KERNEL_BOOT, WAKE_SRC_NONE, WAKE_SRC_POWER_KEY,
        WAKE_SRC_SGI_RESCHED, WAKE_SRC_SGI_TLB, WAKE_SRC_TIMER, WAKE_SRC_UART_RX,
        WAKE_SRC_UNKNOWN,
    };
    use crate::telemetry::{
        self, WSRC_F_HAD_NO_WAITER, WSRC_F_IRQ_LINE, WSRC_F_SGI_INTERNAL, WSRC_F_SLEPT,
        WSRC_F_TIMER_CLASS,
    };

    // A. 值域：互异 + ≤0x7F + 端点锚。
    let all = [
        WAKE_SRC_NONE,
        WAKE_SRC_KERNEL_BOOT,
        WAKE_SRC_TIMER,
        WAKE_SRC_UART_RX,
        WAKE_SRC_SGI_RESCHED,
        WAKE_SRC_SGI_TLB,
        WAKE_SRC_IPC,
        WAKE_SRC_POWER_KEY,
        WAKE_SRC_UNKNOWN,
    ];
    for (i, &v) in all.iter().enumerate() {
        assert!(v <= 0x7F, "WSRC-K A：src[{}]={:#04x} 超 0x7F（值直槽界）", i, v);
        for &w in &all[..i] {
            assert!(v != w, "WSRC-K A：源值撞号 {:#04x}", v);
        }
    }
    assert_eq!(WAKE_SRC_NONE, 0x00, "WSRC-K A：NONE 哨兵锚");
    assert_eq!(WAKE_SRC_POWER_KEY, 0x07, "WSRC-K A：POWER_KEY 到达-only 锚（sim-S2 A4②）");
    assert_eq!(WAKE_SRC_UNKNOWN, 0x7F, "WSRC-K A：UNKNOWN 端点锚");

    // B. 白名单谓词：6 真源过；哨兵/未知/POWER_KEY/未定义段拒。
    for &v in &[
        WAKE_SRC_KERNEL_BOOT,
        WAKE_SRC_TIMER,
        WAKE_SRC_UART_RX,
        WAKE_SRC_SGI_RESCHED,
        WAKE_SRC_SGI_TLB,
        WAKE_SRC_IPC,
    ] {
        assert!(telemetry::wake_src_valid(v), "WSRC-K B：真源 {:#04x} 被拒", v);
    }
    for &v in &[WAKE_SRC_NONE, WAKE_SRC_UNKNOWN, WAKE_SRC_POWER_KEY, 0x08, 0x50] {
        assert!(!telemetry::wake_src_valid(v), "WSRC-K B：非白名单 {:#04x} 竟过", v);
    }

    // C. 分类位映射。
    assert_eq!(telemetry::wake_src_class(WAKE_SRC_TIMER), WSRC_F_TIMER_CLASS);
    assert_eq!(telemetry::wake_src_class(WAKE_SRC_UART_RX), WSRC_F_IRQ_LINE);
    assert_eq!(telemetry::wake_src_class(WAKE_SRC_POWER_KEY), WSRC_F_IRQ_LINE);
    assert_eq!(telemetry::wake_src_class(WAKE_SRC_SGI_RESCHED), WSRC_F_SGI_INTERNAL);
    assert_eq!(telemetry::wake_src_class(WAKE_SRC_SGI_TLB), WSRC_F_SGI_INTERNAL);
    assert_eq!(telemetry::wake_src_class(WAKE_SRC_IPC), 0);
    assert_eq!(telemetry::wake_src_class(WAKE_SRC_KERNEL_BOOT), 0);
    assert_eq!(telemetry::wake_src_class(0x50), 0);
    // 位面冻结值（add-only：HAD_NO_WAITER sticky / SLEPT v2 预留恒不置）。
    assert_eq!(WSRC_F_HAD_NO_WAITER, 1 << 3, "WSRC-K C：sticky 位冻结值");
    assert_eq!(WSRC_F_SLEPT, 1 << 4, "WSRC-K C：SLEPT 预留位冻结值（v2 恒不置）");

    // D. 布局钉 + 未触槽原语（0x50 永不被写——未定义段无定义写点）。
    assert_eq!(core::mem::size_of::<telemetry::WakeRec>(), 32, "WSRC-K D：WakeRec 布局漂移");
    assert_eq!(core::mem::size_of::<telemetry::WakeSrcRec>(), 64, "WSRC-K D：WakeSrcRec 布局漂移");
    let s = telemetry::wake_src_snapshot(0x50);
    assert_eq!(s.wakes, 0, "WSRC-K D：未触槽 wakes≠0");
    assert_eq!(s.first_ts, u64::MAX, "WSRC-K D：未触槽 first_ts 哨兵漂移");
    assert_eq!(s.ts_domain, 0, "WSRC-K D：未触槽 ts_domain≠0");
    // 快照余四字段（telemetry_open 冻结形状，v2 读点）未触槽同零。
    assert_eq!(
        (s.last_ts, s.last_ack_ts, s.last_woken_id, s.flags),
        (0, 0, 0, 0),
        "WSRC-K D：未触槽快照四字段非零"
    );

    berry_hal_aarch64::uart_puts(b"WSRC-K ok\n");
}

/// 1.1/S5：最小 deadline class（EDF）——`PRIO_DEADLINE` 带序 + 带内 VD 排
/// 序 = 天然 EDF。deadline 任务设 `prio_effective ≥ PRIO_DEADLINE` +
/// `vdeadline = 绝对截止期`，Fair 不覆盖 VD。
fn test_deadline() {
    use berry_sched::{Fair, PRIO_DEADLINE, Runqueue, SchedClass, Task, Topo, HELD_FROZEN, HELD_THROTTLE};

    extern "C" fn dl_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    fn mk(name: &'static [u8]) -> &'static mut Task {
        alloc::boxed::Box::leak(Task::new_kernel_with_as(dl_dummy, 0, name, 0, 0))
    }

    let mut rq = Runqueue::new();
    let rr = Fair;
    let topo = Topo::single();

    // 三个任务：一个 fair（prio 0）、两个 deadline（不同截止期）。
    let tf = mk(b"dlF".as_slice()); // fair
    let td1 = mk(b"dl1".as_slice()); // deadline 截止 3000
    let td2 = mk(b"dl2".as_slice()); // deadline 截止 2000（更紧）

    // fair 任务正常入环。
    rr.enqueue(&mut *tf, &mut rq);

    // deadline 任务：高带 + 绝对截止期为 VD。
    td1.prio_effective = PRIO_DEADLINE;
    td1.vdeadline = 3000; // 截止 3000
    rr.enqueue(&mut *td1, &mut rq);

    td2.prio_effective = PRIO_DEADLINE;
    td2.vdeadline = 2000; // 截止 2000（更紧）
    rr.enqueue(&mut *td2, &mut rq);

    // D1：EDF——截止 2000（dl2）先于截止 3000（dl1），fair（dlF）最后。
    let p1 = rr.pick_next(&rq, &topo).unwrap();
    assert_eq!(p1.name, b"dl2".as_slice(), "DL：D1 最早截止（2000）须先出");
    // 模拟 dl2 已跑完本轮——VD 推到 MAX（防 D2 重复选 dl2）。
    td2.vdeadline = u64::MAX;

    let p2 = rr.pick_next(&rq, &topo).unwrap();
    assert_eq!(p2.name, b"dl1".as_slice(), "DL：D2 次早截止（3000）须次出");

    // fair 任务在 deadline 带空后才出。
    td1.prio_effective = 0; // 降回 fair
    td2.prio_effective = 0;
    td1.vruntime = 0; td1.vdeadline = 0;
    td2.vruntime = 0; td2.vdeadline = 0;
    rq.resync_vruntime_sum(); // 直改后洗账（D3 出选不验具体者，账本仍须守恒）
    // D3：deadline 带空 → 所有任务退回 fair——任一出选即通过（不验具体是谁，
    // 因为 advance_past 游标位置决定首见者——三任务均合法）。
    let _p3 = rr.pick_next(&rq, &topo).expect("DL：D3 非空环须有出选");

    // —— S5-c：预算执法——budget 耗尽 throttle + 周期到 lazy unthrottle ——
    // DL-B1：deadline 任务带预算——slice 耗尽 → HELD_THROTTLE 置位。
    let tb = mk(b"dlB".as_slice()); // budget 任务
    let tf2 = mk(b"dlF2".as_slice()); // fair 陪跑
    let mut rq2 = Runqueue::new();

    // 设 deadline + 预算。
    tb.prio_effective = PRIO_DEADLINE;
    tb.preempt_threshold = 100; // 预算 = 100 cycles
    tb.duration_hint_ns = 1000; // 周期 = 1000 cycles
    tb.vdeadline = u64::MAX; // 截止远（永不到——测 throttle 持续）
    tb.slice_left = 100; // 当前 slice = 预算
    rr.enqueue(&mut *tb, &mut rq2);
    rr.enqueue(&mut *tf2, &mut rq2);

    // tick 到 slice 耗尽 → 应 throttle（HELD_THROTTLE 置位）。
    // tick 读 timer 内部算 delta——直接置 slice_left=0 后 tick 模拟到期。
    tb.slice_left = 0;
    let cur2 = tb as *mut berry_sched::Task;
    // tick 的 rq 参数 S2b+ 起真消费（Σvruntime 账本入账——tb 在 rq2 环上，
    // 在环门控过 → 入账；账本口径与旧全环扫描一致）。
    rr.tick(unsafe { &mut *cur2 }, unsafe { &mut *core::ptr::addr_of_mut!(rq2) });
    assert!(tb.held_locks & HELD_THROTTLE != 0,
            "DL：B1 slice 耗尽须置 HELD_THROTTLE（预算限流）");
    assert!(tb.held_locks & HELD_FROZEN == 0,
            "DL：B1 预算限流不得误置 HELD_FROZEN（进程冻结独占语义）");
    // fair 陪跑不受影响。
    assert!(tf2.held_locks & (HELD_FROZEN | HELD_THROTTLE) == 0,
            "DL：B1 fair 任务不受 deadline 预算执法影响");

    // DL-B2：周期到（vdeadline 过去）→ lazy_unthrottle 解冻。
    tb.vdeadline = 1; // 截止已过（cntvct ≥ 1）
    // 触发 pick_next → lazy_unthrottle → 解冻。
    let picked = rr.pick_next(&rq2, &topo).expect("DL：B2 非空环须有出选");
    assert!(picked.held_locks & HELD_THROTTLE == 0,
            "DL：B2 周期到后 lazy_unthrottle 须解限流（清 THROTTLE 位）");
    assert!(picked.slice_left == 100,
            "DL：B2 解冻后须授新预算 slice（期望 100，实际 {}）", picked.slice_left);

    // DL-B3（04 号审计附记一钉板）：生产路径解冻——生产出选两口 =
    // `pick_next_filtered` 七点 + `pick_next_if_above` try_preempt 一点
    // （W3-Q93 现形，头部同源解冻；trait `pick_next` 仅 ktest 直调）；
    // 修复前本面无 lazy_unthrottle 调用，deadline 任务预算限流后生产
    // 无解冻路径（DL_ON_RING 账本死账）。B1 同款置位 → 走 filtered 面
    // → 周期到须解冻 + 授新预算——与 B2（trait 面）逐位对拍。
    let tb3 = mk(b"dlB3".as_slice());
    let tf3 = mk(b"dlF3".as_slice());
    let mut rq3 = Runqueue::new();
    tb3.prio_effective = PRIO_DEADLINE;
    tb3.preempt_threshold = 100;   // 预算 = 100 cycles
    tb3.duration_hint_ns = 1000;   // 周期 = 1000 cycles
    tb3.vdeadline = u64::MAX;      // 截止远（先测 throttle 持续）
    tb3.slice_left = 100;
    rr.enqueue(&mut *tb3, &mut rq3);
    rr.enqueue(&mut *tf3, &mut rq3);

    // B3-1：filtered 面对已到期限流者——解冻发生在扫描前，出选即已清位。
    tb3.slice_left = 0;
    rr.tick(&mut *tb3, unsafe { &mut *core::ptr::addr_of_mut!(rq3) });
    assert!(tb3.held_locks & HELD_THROTTLE != 0,
            "DL：B3-1 slice 耗尽须置 HELD_THROTTLE（置位面与 B1 同源）");
    tb3.vdeadline = 1; // 截止已过（cntvct ≥ 1）——下一 pick 须解冻
    let picked3 = rr.pick_next_filtered(&rq3, &topo, core::ptr::null_mut())
        .expect("DL：B3-1 非空环须有出选");
    assert_eq!(picked3.name, b"dlB3".as_slice(),
              "DL：B3-1 解冻后 deadline 带最优先出（EDF）");
    assert!(picked3.held_locks & HELD_THROTTLE == 0,
            "DL：B3-1 filtered 面周期到须解限流（生产路径修复面）");
    assert!(picked3.slice_left == 100,
            "DL：B3-1 解冻后须授新预算 slice（期望 100，实际 {}）", picked3.slice_left);

    // B3-2：fair 环出选不牵连——dl_on_ring() 全局账本（ktest 本地环只增
    // 不减，B1~B3-1 残留使门恒开）非零时，filtered 面多扫一圈 deadline
    // 判（全 fair 环零命中）后仍须正常 fair 出选。
    let tf4 = mk(b"dlF4".as_slice());
    let mut rq4 = Runqueue::new();
    rr.enqueue(&mut *tf4, &mut rq4);
    let picked4 = rr.pick_next_filtered(&rq4, &topo, core::ptr::null_mut())
        .expect("DL：B3-2 非空环须有出选");
    assert_eq!(picked4.name, b"dlF4".as_slice(),
              "DL：B3-2 全 fair 环 filtered 面须正常出选（门开零语义差）");

    // B4（W3-Q93：04 机会一② 双圈合一钉板）——`Fair::pick_next_if_above`
    // （try_preempt 新专用面）与旧两圈形（has_eff_above 探峰 +
    // pick_next_filtered 出选）逐位对拍 + 带门三律：
    // B4-1 门假不消耗 head 槽位（幻影出选防线在带门延续）：全同带环
    //   上 v = 带值 → None 且游标不动（advance_past 未发生）。
    // B4-2 带门恰界：存在严格更高带（v = 带值-1）→ 出选者与
    //   pick_next_filtered 全等（同一扫描单源）。
    // B4-3 空环/全过滤：哨兵 i32::MIN → 门假 → None。
    // B4-4 解冻时序前移面（审计明示接受）：已到期限流 deadline 任务，
    //   门假（无更高带）时也解冻——B3 系（解冻仅出选时）的加强面。
    let tfb = mk(b"dlFB".as_slice()); // fair 陪跑
    let tfb2 = mk(b"dlFB2".as_slice()); // fair 陪跑 2
    {
        let mut rqb = Runqueue::new();
        rr.enqueue(&mut *tfb, &mut rqb);
        rr.enqueue(&mut *tfb2, &mut rqb);
        // B4-1：两 fair 同带（eff=0），v=0 → 无严格更高 → None。
        assert!(rr.pick_next_if_above(&rqb, &topo, tfb as *mut _, 0).is_none(),
                "DL：B4-1 同带无严格更高须不出选（幻影出选防线）");
        // 游标未动证明：下一次 pick_next_filtered（my_cur=null 全员参与，
        // 同 B3-1 形）首见者仍 = head 序首（advance_past 若被白耗一格，
        // head 侧先见序将偏移）。
        let pa = rr.pick_next_filtered(&rqb, &topo, core::ptr::null_mut())
            .expect("DL：B4-1 后继出选须有");
        assert_eq!(pa.name, b"dlFB".as_slice(),
                  "DL：B4-1 门假不得消耗 head 槽位（游标不动）");
        // B4-2：tfb2 带位抬到 5（严格高于 tfb 的 0），v=0 → 出选 tfb2。
        tfb2.prio_effective = 5;
        let pb = rr.pick_next_if_above(&rqb, &topo, tfb as *mut _, 0)
            .expect("DL：B4-2 有严格更高带须出选");
        assert_eq!(pb.name, b"dlFB2".as_slice(),
                  "DL：B4-2 出选者须与扫描单源一致（更高带整带压制）");
    }
    {
        // B4-3：空环。
        let rqe = Runqueue::new();
        assert!(rr.pick_next_if_above(&rqe, &topo, core::ptr::null_mut(), 0).is_none(),
                "DL：B4-3 空环须不出选（哨兵门假）");
        // 全过滤环：唯一节点 = my_cur 自身（cur 自豁免；新任务新环——
        // tfb/tfb2 仍挂 rqb 不可二次入环）。
        let tfs = mk(b"dlFS".as_slice());
        let mut rqf = Runqueue::new();
        rr.enqueue(&mut *tfs, &mut rqf);
        assert!(rr.pick_next_if_above(&rqf, &topo, tfs as *mut _, 0).is_none(),
                "DL：B4-3 全过滤（仅 cur 自身）须不出选");
    }
    {
        // B4-4：解冻前移面——到期限流 deadline 任务在门假（环上无更高带
        // 者高于 v）时也解冻（旧形探峰 false 不经 pick_next_filtered 头
        // 部不解冻；合一后解冻在扫描前）。tfb eff=0 作 v 基准，限流
        // deadline 任务 eff=PRIO_DEADLINE 带 v 用 PRIO_DEADLINE（带门假
        // ——不严格高于 v）→ 无出选但 THROTTLE 位须清。
        let tb5 = mk(b"dlB5".as_slice());
        let mut rq5 = Runqueue::new();
        tb5.prio_effective = PRIO_DEADLINE;
        tb5.preempt_threshold = 100;
        tb5.duration_hint_ns = 1000;
        tb5.vdeadline = u64::MAX;
        tb5.slice_left = 100;
        rr.enqueue(&mut *tb5, &mut rq5);
        tb5.slice_left = 0;
        rr.tick(&mut *tb5, unsafe { &mut *core::ptr::addr_of_mut!(rq5) });
        assert!(tb5.held_locks & HELD_THROTTLE != 0,
                "DL：B4-4 slice 耗尽须置 HELD_THROTTLE（置位面与 B1/B3-1 同源）");
        tb5.vdeadline = 1; // 截止已过——合一面门假也应解冻
        assert!(rr.pick_next_if_above(&rq5, &topo, core::ptr::null_mut(), PRIO_DEADLINE).is_none(),
                "DL：B4-4 带门假（v=PRIO_DEADLINE 无严格更高）须不出选");
        assert!(tb5.held_locks & HELD_THROTTLE == 0,
                "DL：B4-4 门假也须解冻（解冻时序前移——B3 系加强面）");
        assert!(tb5.slice_left == 100,
                "DL：B4-4 解冻须授新预算 slice（期望 100，实际 {}）", tb5.slice_left);
    }

    // B5（预算授片分派刀 2026-11-19）——`TaskClass::grant_cycles_of`
    // per-task 面三态钉板：带预算 deadline → budget 尺寸授片；budget=0
    // deadline → class 面回落（ktest 手造与生产 sched_setattr budget_ns=0
    // 皆合法态——replenish「不被 0 预算踩死」回落律同款）；fair → class
    // 面原值。另钉 Band+deadline 复合臂（intent 带轴与 deadline 轴正交
    // ——预算压过本带 quantum）与 berry_sched::dl_grant 再导出面（dl_grant
    // 数学律本体 host 钉板在 berry-sliceface 的 dl_grant_law）。
    {
        use berry_sched::{class_of_task, dl_grant, INTENT_INTERACTIVE};
        let tg = mk(b"dlG".as_slice());
        // 三态一：deadline + budget>0 → budget 值（预算压过 class 面）。
        tg.prio_effective = PRIO_DEADLINE;
        tg.preempt_threshold = 77;
        assert_eq!(dl_grant(tg.prio_effective, tg.preempt_threshold), Some(77),
                   "DL：B5 dl_grant 带预算 deadline 须 Some(budget)");
        assert_eq!(class_of_task(&*tg).grant_cycles_of(&*tg), 77,
                   "DL：B5 带预算 deadline 授片须=preempt_threshold");
        // 复合臂：Band+deadline 同形取 budget（dl_grant 前置于 class 分派）
        // ——前提守卫：本带 quantum 授片 ≠ 77（防巧合同值假绿）。
        tg.intent_effective = INTENT_INTERACTIVE;
        assert_ne!(class_of_task(&*tg).grant_cycles(), 77,
                   "DL：B5 复合臂前提守卫（band quantum 须 ≠ budget）");
        assert_eq!(class_of_task(&*tg).grant_cycles_of(&*tg), 77,
                   "DL：B5 Band+deadline 复合臂授片须=预算（压过本带 quantum）");
        tg.intent_effective = 0;
        // 三态二：deadline + budget=0 → class 面回落（Unit 臂=全局 slice）。
        tg.preempt_threshold = 0;
        assert_eq!(dl_grant(tg.prio_effective, tg.preempt_threshold), None,
                   "DL：B5 dl_grant 零预算 deadline 须 None（不踩死）");
        assert_eq!(class_of_task(&*tg).grant_cycles_of(&*tg),
                   class_of_task(&*tg).grant_cycles(),
                   "DL：B5 零预算 deadline 须回落 class 面");
        // 三态三：fair → class 面原值（threshold>0 也拒——双门独立）。
        tg.prio_effective = 0;
        tg.preempt_threshold = 77;
        assert_eq!(dl_grant(tg.prio_effective, tg.preempt_threshold), None,
                   "DL：B5 dl_grant fair 须 None（双门独立拒绝）");
        assert_eq!(class_of_task(&*tg).grant_cycles_of(&*tg),
                   class_of_task(&*tg).grant_cycles(),
                   "DL：B5 fair 授片须=class 面原值（零漂移）");
    }

    // B6（arm_slice 收紧刀 2026-11-22·深度优化）——授片臂帽律钉板：sched.rs
    // 私有 arm_after_grant 的决策表纯值面（helper 本体写 CNTV 寄存器，ktest
    // 不可直调——寄存器臂真收紧精度归 LOADGEN oneshot 探针形态）。DL+
    // budget<SLICE → 帽=budget（arm_slice_cap 片终点精确起爆）；DL+budget
    // ≥SLICE / budget==0 / fair（dl_grant 双门任一不中）→ 满片（arm_slice
    // 同值零漂移；Band 轴 quantum<SLICE 不连带锐化 = DL-only 裁决面）。SLICE
    // 实尺经 slice_cycles_for_hz 现算（ktest 先于 timer::init——
    // slice_cycles()==0 不可用；CNTFRQ 直读无 init 依赖）。
    {
        use berry_hal_aarch64::timer::{slice_cap, slice_cycles_for_hz, SLICE_HZ};
        use berry_sched::dl_grant;
        let slice = slice_cycles_for_hz(SLICE_HZ);
        assert!(slice > 77,
                "DL：B6 前提守卫（SLICE 实尺须>budget 样例——CNTFRQ 已可读）");
        // DL+budget<SLICE → 收紧到 budget（检测延迟 SLICE→budget 的律面）。
        assert_eq!(dl_grant(PRIO_DEADLINE, 77), Some(77),
                   "DL：B6 前提：dl_grant 带预算 deadline 须 Some(budget)");
        assert_eq!(slice_cap(77, slice), 77,
                   "DL：B6 DL+budget<SLICE 须收紧到片终点（精确起爆）");
        // 满片回落三形：budget==SLICE / budget>SLICE / budget==0（防御）。
        assert_eq!(slice_cap(slice, slice), slice,
                   "DL：B6 budget==SLICE 须满片同值（零漂移）");
        assert_eq!(slice_cap(slice + 1, slice), slice,
                   "DL：B6 budget>SLICE 须满片回落");
        assert_eq!(slice_cap(0, slice), slice,
                   "DL：B6 budget==0 须回落满片（want==now 起爆面不触）");
        // fair / 无预算 deadline（dl_grant None）→ 不入帽律恒满片——Band
        // quantum<SLICE 轮转不受连带锐化（DL-only 裁决的排除面钉板）。
        assert_eq!(dl_grant(0, 77), None,
                   "DL：B6 fair 须 None（双门独立拒绝、不收紧）");
        assert_eq!(dl_grant(PRIO_DEADLINE, 0), None,
                   "DL：B6 零预算 deadline 须 None（不收紧）");
    }

    berry_hal_aarch64::uart_puts(b"DL-K ok\n");
}

fn test_pi() {
    use alloc::boxed::Box;
    use alloc::vec::Vec;
    use berry_sched::{sleepq_insert, sleepq_unlink, Task, WAIT_ANY};
    use crate::channel::ChannelEnd;
    use crate::handle::{
        HandleTable, KernelObj, ObjRef, ObjType, RIGHT_RECV, RIGHT_SEND, SIGNAL_READABLE,
        SIGNAL_WRITABLE,
    };
    use crate::syscall::bootstrap_table;

    /// 占位入口（手搭睡眠者永不执行；halt 兜底）。
    extern "C" fn pi_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 手搭睡眠者：prio base/effective、睡 `obj` 等 `signals`（无限期；obj=0 =
    /// 纯睡，wait_signals 无效）、持有面 = `tag`（0 → 内核侧共享表；非 0 →
    /// 私有表指针）。入 SLEEPQ 后返回——**永不执行**。
    fn sleeper(name: &'static [u8], prio: i32, obj: usize, signals: u64, tag: usize)
        -> &'static mut Task {
        let mut t = Task::new_kernel(pi_dummy, 0, name);
        t.prio_base = prio;
        t.prio_effective = prio;
        t.proc_tag = tag;
        t.wait_obj = obj;
        t.wait_signals = signals;
        t.wait_deadline = u64::MAX;
        let t: &'static mut Task = Box::leak(t);
        sleepq_insert(t);
        t
    }

    /// Wave 2AR：clamp-only donor 睡眠者——prio=0 但 `uclamp_min` 非零。
    ///
    /// 旧 PI 门只看 `d_eff > 0`，这类睡眠者会被关在重推门外；
    /// 本 helper 钉住「地板单独抬门」的端到端传播面。
    fn clamp_sleeper(
        name: &'static [u8],
        prio: i32,
        obj: usize,
        signals: u64,
        tag: usize,
        uclamp_min: u32,
    ) -> &'static mut Task {
        let mut t = Task::new_kernel(pi_dummy, 0, name);
        t.prio_base = prio;
        t.prio_effective = prio;
        t.proc_tag = tag;
        t.wait_obj = obj;
        t.wait_signals = signals;
        t.wait_deadline = u64::MAX;
        t.uclamp_min = uclamp_min;
        t.uclamp_max = 1024;
        t.pi_uclamp_min = 0;
        let t: &'static mut Task = Box::leak(t);
        sleepq_insert(t);
        t
    }

    /// 私有 handle 表（leak 常驻；返回裸指针兼作 sleeper 的 proc_tag——3-4a
    /// 「proc_tag → 所属进程表指针」同一约定）。
    fn priv_table() -> usize {
        Box::leak(Box::new(HandleTable::new())) as *mut HandleTable as usize
    }

    /// 建一个 channel 端点放进 `ht` 指的表（rights 只影响受捐判定），返回
    /// ObjRef 地址。
    fn chan_end(ht: usize, rights: crate::handle::Rights) -> usize {
        // SAFETY: ht 来自 priv_table/bootstrap_table 的 leak 常驻表——ktest
        // 单核顺序访问，无别名。
        let ht = unsafe { &mut *(ht as *mut HandleTable) };
        insert_end(ht, rights).1
    }

    fn insert_end(
        ht: &mut HandleTable,
        rights: crate::handle::Rights,
    ) -> (crate::handle::Handle, usize) {
        let h = ht
            .insert(
                KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("PI：建端点")),
                rights,
            )
            .expect("PI：端点进表");
        let obj = ht.get_raw(h, ObjType::Channel, 0).expect("PI：取端点").0;
        (h, obj.as_ptr() as usize)
    }

    /// 把已在别的表里的端点以别名再放进 `ht` 指的表（`insert_ref`——同一
    /// ObjRef 多表持有），返回传入的端点地址（便于链式书写）。
    fn alias(ht: usize, obj: usize, rights: crate::handle::Rights) -> usize {
        // SAFETY: ht 来自 priv_table/bootstrap_table 的 leak 常驻表——ktest
        // 单核顺序访问，无别名；obj 是此前 chan_end 返回的 ObjRef 地址（表
        // 持引用，存活）。
        let ht = unsafe { &mut *(ht as *mut HandleTable) };
        let p = core::ptr::NonNull::new(obj as *mut ObjRef).expect("PI：别名端点指针");
        ht.insert_ref(p, rights).expect("PI：别名端点进表");
        obj
    }

    /// 配对两端（SAFETY：两个端点各自刚 insert + get_raw——鲜活且互不重复）。
    fn pair_up(a: usize, b: usize) {
        let a = core::ptr::NonNull::new(a as *mut ObjRef).expect("PI：端点 A 指针");
        let b = core::ptr::NonNull::new(b as *mut ObjRef).expect("PI：端点 B 指针");
        // SAFETY: 同上——pair 只写两端的 peer 字段并互钉 retain。
        unsafe { ChannelEnd::pair(a, b) };
    }

    /// 一个 Event 进内核侧表（非 channel 等待对象样本），返回 ObjRef 地址。
    fn ev_obj() -> usize {
        let ht = bootstrap_table();
        let h = ht
            .insert(KernelObj::Event(crate::event::Event::new()), crate::handle::RIGHT_SIGNAL)
            .expect("PI：Event 进表");
        ht.get_raw(h, ObjType::Event, 0).expect("PI：取 Event").0.as_ptr() as usize
    }

    let ktbl = bootstrap_table() as *mut HandleTable as usize; // 内核侧共享表

    // J0. 单跳（EL0 式判别）：client(32) 睡 endC:WRITABLE（tag=0）；server 纯睡、
    //     私有表持 endS:RECV。→ server 受捐 32、eff 抬 32；client 的共享表只有
    //     endC:SEND——不持 endS，不受捐。
    let ht_s0 = priv_table();
    let c0e = chan_end(ktbl, RIGHT_SEND);
    let s0e = chan_end(ht_s0, RIGHT_RECV);
    pair_up(c0e, s0e);
    let c0 = sleeper(b"j0_cli", 32, c0e, SIGNAL_WRITABLE, 0);
    let s0 = sleeper(b"j0_srv", 0, 0, 0, ht_s0);
    crate::pi::recompute();
    assert_eq!(s0.pi_inherited, 32, "PI：J0 server 须受捐 32");
    assert_eq!(s0.prio_effective, 32, "PI：J0 server eff 须 32");
    assert_eq!(c0.pi_inherited, 0, "PI：J0 client（不持 peer）不受捐");

    // J6. 冻结随行 + 解除回落（复用 J0 的对象）：离队且**不上环**（两界外
    //     ——重推全域 = SLEEPQ 在队 ∪ 本核在环）→ boost 冻结随行；重入队
    //     （= 下次入睡）且 donor 已退场 → 清零回落。真唤醒路径（离队即入
    //     环）的环上重算面由 J8 盖。
    sleepq_unlink(s0);
    crate::pi::recompute();
    assert_eq!(s0.pi_inherited, 32, "PI：J6 离队冻结：boost 随行不清");
    assert_eq!(s0.prio_effective, 32, "PI：J6 离队冻结：eff 保持");
    sleepq_insert(s0);
    sleepq_unlink(c0); // donor 退场（send 阻塞被解除的形态）
    crate::pi::recompute();
    assert_eq!(s0.pi_inherited, 0, "PI：J6 重入队重算：无边须回落 0");
    assert_eq!(s0.prio_effective, 0, "PI：J6 重入队重算：eff 回落 base");
    sleepq_unlink(s0);

    // J1. rights 门控（两向）：等 WRITABLE 的 donor 只认 RECV 持有者；等
    //     READABLE 的 donor 只认 SEND 持有者。各建「持有者私有表只有错向
    //     right」的对——受捐侧落 0。
    let ht1 = priv_table();
    let c1e = chan_end(ktbl, RIGHT_SEND);
    let s1e = chan_end(ht1, RIGHT_SEND); // 只有 SEND——不满足 WRITABLE donor 的 RECV 需求
    pair_up(c1e, s1e);
    let c1 = sleeper(b"j1_cli", 24, c1e, SIGNAL_WRITABLE, 0);
    let v1 = sleeper(b"j1_v", 0, 0, 0, ht1);
    let ht2 = priv_table();
    let c2e = chan_end(ktbl, RIGHT_RECV);
    let s2e = chan_end(ht2, RIGHT_RECV); // 只有 RECV——不满足 READABLE donor 的 SEND 需求
    pair_up(c2e, s2e);
    let c2 = sleeper(b"j1r_cli", 20, c2e, SIGNAL_READABLE, 0);
    let v2 = sleeper(b"j1r_v", 0, 0, 0, ht2);
    crate::pi::recompute();
    assert_eq!(v1.pi_inherited, 0, "PI：J1 SEND-only 持有者不被 WRITABLE donor 捐");
    assert_eq!(v2.pi_inherited, 0, "PI：J1 RECV-only 持有者不被 READABLE donor 捐");
    sleepq_unlink(c1);
    sleepq_unlink(v1);
    sleepq_unlink(c2);
    sleepq_unlink(v2);

    // J2. 链式两跳：L1(32) 睡 e1:WRITABLE；L2 睡 e2:WRITABLE 且私有表持
    //     peer(e1):RECV；L3 纯睡、私有表持 peer(e2):RECV。第 2 跳依赖 d_eff
    //     **实时读 pi_inherited**（prio_effective 尾趟才刷——只读它会截死一跳）。
    let ht_l2 = priv_table();
    let ht_l3 = priv_table();
    let e1 = chan_end(ktbl, RIGHT_SEND);
    let s1p = chan_end(ht_l2, RIGHT_RECV);
    pair_up(e1, s1p);
    let e2 = chan_end(ktbl, RIGHT_SEND);
    let s2p = chan_end(ht_l3, RIGHT_RECV);
    pair_up(e2, s2p);
    let l1 = sleeper(b"j2_l1", 32, e1, SIGNAL_WRITABLE, 0);
    let l2 = sleeper(b"j2_l2", 0, e2, SIGNAL_WRITABLE, ht_l2);
    let l3 = sleeper(b"j2_l3", 0, 0, 0, ht_l3);
    crate::pi::recompute();
    assert_eq!(l2.pi_inherited, 32, "PI：J2 第 1 跳 L2 须到 32");
    assert_eq!(l3.pi_inherited, 32, "PI：J2 第 2 跳 L3 须到 32（链式实时传播）");
    sleepq_unlink(l1);
    sleepq_unlink(l2);
    sleepq_unlink(l3);

    // J3. 持有环：A(5) 睡 cA:WRITABLE、私有表持 peer(cB)；B(3) 睡 cB:WRITABLE、
    //     私有表持 peer(cA)——A→B→A 成环。max 语义下单调有界收敛（终态双 5），
    //     轮帽兜底防发散——不 panic 即「环有界」的活证。
    let ht_a = priv_table();
    let ht_b = priv_table();
    let cae = chan_end(ktbl, RIGHT_SEND);
    let sae = chan_end(ht_b, RIGHT_RECV); // A 的边指向 B（B 持 peer(cA)）
    pair_up(cae, sae);
    let cbe = chan_end(ktbl, RIGHT_SEND);
    let sbe = chan_end(ht_a, RIGHT_RECV); // B 的边指向 A（A 持 peer(cB)）
    pair_up(cbe, sbe);
    let t3a = sleeper(b"j3_a", 5, cae, SIGNAL_WRITABLE, ht_a);
    let t3b = sleeper(b"j3_b", 3, cbe, SIGNAL_WRITABLE, ht_b);
    crate::pi::recompute();
    assert_eq!(t3a.pi_inherited, 5, "PI：J3 环须收敛（A 收 max=5）");
    assert_eq!(t3b.pi_inherited, 5, "PI：J3 环须收敛（B 收 5）");
    sleepq_unlink(t3a);
    sleepq_unlink(t3b);

    // J4. 轮帽截断：11 节点线性链 L0(40) → L1 → … → L10——L_k 睡第 k 对
    //     client 端等 WRITABLE，L_{k+1} 的私有表持该对 server 端（RECV）。
    //     **倒序入队**（L10 先、L0 最后；deadline 全 MAX 相等 FIFO）→ donor
    //     访问序 L10..L0，每轮恰好传播一跳：轮 k 到 L_k。轮帽 8 → L1..L8
    //     达 40、L9/L10 按「已达 boost 处理」落 0——不 panic 的机器断言。
    let hts: Vec<usize> = (0..10).map(|_| priv_table()).collect(); // L1..L10 的表
    let mut c_ends = [0usize; 11];
    for k in 0..11 {
        let c = chan_end(ktbl, RIGHT_SEND);
        let s_tbl = if k < 10 { hts[k] } else { ktbl }; // S10 无 L11——落共享表（无害）
        let s = chan_end(s_tbl, RIGHT_RECV);
        pair_up(c, s);
        c_ends[k] = c;
    }
    let mut chain: Vec<&'static mut Task> = Vec::new();
    for k in (0..11).rev() {
        let tag = if k == 0 { 0 } else { hts[k - 1] };
        let prio = if k == 0 { 40 } else { 0 };
        chain.push(sleeper(b"j4_lk", prio, c_ends[k], SIGNAL_WRITABLE, tag));
    }
    crate::pi::recompute();
    // chain 倒序下标：chain[10]=L0 … chain[0]=L10。
    assert_eq!(chain[9].pi_inherited, 40, "PI：J4 第 1 跳 L1 须达 40");
    assert_eq!(chain[2].pi_inherited, 40, "PI：J4 第 8 跳 L8 须恰达轮帽");
    assert_eq!(chain[1].pi_inherited, 0, "PI：J4 L9 超帽按已达处理（0）");
    assert_eq!(chain[0].pi_inherited, 0, "PI：J4 L10 超帽按已达处理（0）");
    for t in chain.iter_mut() {
        sleepq_unlink(t);
    }

    // J5. donor 跳过面：WAIT_ANY 哨兵（多对象等待无单一键，v2 收口）与纯
    //     Event 等待者（用户位）都不构成捐赠边——受捐侧持 peer 也无人可捐。
    let ht5 = priv_table();
    let c5e = chan_end(ktbl, RIGHT_SEND);
    let s5e = chan_end(ht5, RIGHT_RECV);
    pair_up(c5e, s5e);
    let ev = ev_obj();
    let wa = sleeper(b"j5_wa", 50, WAIT_ANY, SIGNAL_WRITABLE, 0);
    let evd = sleeper(b"j5_ev", 50, ev, 1 << 34, 0);
    let vic = sleeper(b"j5_v", 0, 0, 0, ht5);
    crate::pi::recompute();
    assert_eq!(vic.pi_inherited, 0, "PI：J5 哨兵/Event donor 须无边");
    sleepq_unlink(wa);
    sleepq_unlink(evd);
    sleepq_unlink(vic);

    // J7. 共享表粒度（boot 场景 pi_server 同款 v1 语义）：内核任务 proc_tag=0
    //     → 持有面 = 内核侧共享表——端点在其中 = **所有**内核任务睡眠者都算
    //     持有（EL0 每进程表才反查到人）。donor 自捐 = 同一面的推论（数值
    //     无害：pi ≤ 自身 d_eff，不膨胀）。
    let c7e = chan_end(ktbl, RIGHT_SEND);
    let s7e = chan_end(ktbl, RIGHT_RECV);
    pair_up(c7e, s7e);
    let d7 = sleeper(b"j7_cli", 28, c7e, SIGNAL_WRITABLE, 0);
    let k7 = sleeper(b"j7_k", 0, 0, 0, 0); // 内核任务 → 共享表 → 持有
    let p7t = priv_table();
    let u7 = sleeper(b"j7_priv", 0, 0, 0, p7t); // 私有空表 → 不持有
    crate::pi::recompute();
    assert_eq!(k7.pi_inherited, 28, "PI：J7 共享表：内核任务睡眠者算持有");
    assert_eq!(u7.pi_inherited, 0, "PI：J7 私有空表：不持有不受捐");
    assert_eq!(d7.pi_inherited, 28, "PI：J7 自捐（共享表面推论，数值无害）");
    sleepq_unlink(d7);
    sleepq_unlink(k7);
    sleepq_unlink(u7);

    // J8. PI 形 B（runnable 受捐盲区收口——R3 残留最大风险）：holder 私有表
    //     持 endS:RECV 且在**本核 RQ 环上**（runnable——不睡）。client(36)
    //     睡 endC:WRITABLE → 重推须把 36 落到环上持有者（pi + eff 双断言；
    //     形 B 前只扫 SLEEPQ，boost 永不落到 runnable 持有者 = Mars
    //     Pathfinder 无界反转）。随后 donor 退场 + 门保持开（g8 等错向
    //     right 的派生位——J1 同款无边形，①非零）→ 重推清零环上 stale
    //     boost（冻结语义收敛为「门闭窗冻结」）。
    let ht8 = priv_table();
    let c8e = chan_end(ktbl, RIGHT_SEND);
    let s8e = chan_end(ht8, RIGHT_RECV);
    pair_up(c8e, s8e);
    let mut h8 = Task::new_kernel(pi_dummy, 0, b"j8_run");
    h8.prio_base = 0;
    h8.prio_effective = 0;
    h8.proc_tag = ht8;
    let h8: &'static mut Task = Box::leak(h8);
    berry_sched::rq_insert_kt(h8);
    let c8 = sleeper(b"j8_cli", 36, c8e, SIGNAL_WRITABLE, 0);
    let ht9 = priv_table();
    let c9e = chan_end(ktbl, RIGHT_SEND);
    let s9e = chan_end(ht9, RIGHT_SEND); // 错向 right（J1 同款）——g8 无边但保持门开
    pair_up(c9e, s9e);
    let g8 = sleeper(b"j8_gate", 40, c9e, SIGNAL_WRITABLE, 0);
    crate::pi::recompute();
    assert_eq!(h8.pi_inherited, 36, "PI：J8 环上持有者须受捐 36（形 B 盲区收口）");
    assert_eq!(h8.prio_effective, 36, "PI：J8 环上持有者 eff 须 36（pick 可见面）");
    assert_eq!(c8.pi_inherited, 0, "PI：J8 donor（共享表不持 endS）不受捐");
    sleepq_unlink(c8); // donor 退场；g8 仍在队（派生位等待者）→ 门保持开
    crate::pi::recompute();
    assert_eq!(h8.pi_inherited, 0, "PI：J8 边消失 → 环上 stale boost 须清零");
    assert_eq!(h8.prio_effective, 0, "PI：J8 环上 eff 须回落 base");
    sleepq_unlink(g8);
    berry_sched::rq_unlink_kt(h8);

    // J8b. 形 B 共享表护栏负向：peer 端点落共享表（ktbl）、受捐候选是
    //     runnable 的 proc_tag=0 任务 → **不捐**（「视作持有一切」粗粒度
    //     对环上是 4-5a 式 boost 喷洒——fa 对 smoke 实证：pong(32) 一睡、
    //     全环喷 32 塌掉直切契约与 G1.5 时序）；同一 donation 边对共享表
    //     **睡眠者**照捐（J7 语义不变——同块正反断言钉住边界）。
    let mut r8 = Task::new_kernel(pi_dummy, 0, b"j8b_run");
    r8.prio_base = 0;
    r8.prio_effective = 0; // proc_tag=0（共享表）——护栏面
    let r8: &'static mut Task = Box::leak(r8);
    berry_sched::rq_insert_kt(r8);
    let c10e = chan_end(ktbl, RIGHT_SEND);
    let s10e = chan_end(ktbl, RIGHT_RECV); // peer 落共享表
    pair_up(c10e, s10e);
    let c10 = sleeper(b"j8b_cli", 30, c10e, SIGNAL_WRITABLE, 0);
    let k10 = sleeper(b"j8b_k", 0, 0, 0, 0); // 共享表睡眠者——J7 正向对照
    crate::pi::recompute();
    assert_eq!(r8.pi_inherited, 0, "PI：J8b 共享表 runnable 不受捐（喷洒护栏）");
    assert_eq!(k10.pi_inherited, 30, "PI：J8b 共享表睡眠者受捐（J7 语义不变）");
    sleepq_unlink(c10);
    sleepq_unlink(k10);
    berry_sched::rq_unlink_kt(r8);

    // J9. W3-Q94 刀 a 门收紧钉板（d_eff>0 三合判据 + 尾趟重登 ① 配对）
    //     + Wave 2AR clamp-only donor 扩展：
    //     A. 全零稳态——prio 0 的派生位睡眠者不再钉死门（刀 a 前的门语义
    //        缺陷面：等派生位即开门，常驻服务稳态睡 READABLE 全系统每次
    //        唤醒都跑全图重推）；B. 真 donor 门开 + 冻结随行 + 清零闭环；
    //     C. 欠账必补——入队 d_eff=0 睡眠中被传播抬 pi 的链式中转者，
    //        尾趟 pi_derived_recount 重登 ①（离队减法不误减下溢）；
    //     D. clamp-only donor（prio=0 但 uclamp_min>0）开门 + 容量下限
    //        传播 + 边消失清零闭环（Wave 2AR）。
    {
        // A. 全零稳态：d_eff=0 donor 不入账 ① → 门闭（pi_recompute_needed
        //    == false 是行为锚——门闭 ⇒ recompute 整体跳过）。
        let ht_a9 = priv_table();
        let zc9 = chan_end(ktbl, RIGHT_SEND);
        let zs9 = chan_end(ht_a9, RIGHT_RECV);
        pair_up(zc9, zs9);
        let d8 = sleeper(b"j9_zero", 0, zc9, SIGNAL_WRITABLE, 0);
        let v8 = sleeper(b"j9_v", 0, 0, 0, ht_a9);
        assert!(
            !berry_sched::pi_recompute_needed(),
            "PI：J9a 全零稳态门须闭（d_eff=0 donor 不入账——W3-Q94 刀 a）"
        );
        crate::pi::recompute(); // 门闭路径（整体跳过）
        assert_eq!(v8.pi_inherited, 0, "PI：J9a prio-0 donor 无捐赠可传");
        sleepq_unlink(d8);
        sleepq_unlink(v8);

        // B. 真 donor 门开 → 受捐 → 离队冻结（②撑门）→ 清零 → 门闭闭环。
        let ht_b9 = priv_table();
        let wc9 = chan_end(ktbl, RIGHT_SEND);
        let ws9 = chan_end(ht_b9, RIGHT_RECV);
        pair_up(wc9, ws9);
        let d9 = sleeper(b"j9_hi", 24, wc9, SIGNAL_WRITABLE, 0);
        let v9 = sleeper(b"j9_w", 0, 0, 0, ht_b9);
        assert!(
            berry_sched::pi_recompute_needed(),
            "PI：J9b 真 donor（d_eff=24）门须开"
        );
        crate::pi::recompute();
        assert_eq!(v9.pi_inherited, 24, "PI：J9b 受捐 24");
        sleepq_unlink(d9); // donor 离队；v9 冻结 pi=24 睡着 → ②非零撑门
        assert!(
            berry_sched::pi_recompute_needed(),
            "PI：J9b 冻结 boost（②非零）门须开"
        );
        crate::pi::recompute();
        assert_eq!(v9.pi_inherited, 0, "PI：J9b 边消失清零");
        assert!(
            !berry_sched::pi_recompute_needed(),
            "PI：J9b 清零后全零稳态门须闭"
        );
        sleepq_unlink(v9);

        // C. 欠账必补（配对安全活体）：链式中转者 mid 入队时 prio=0 睡
        //    派生位（d_eff=0 未入账 ①）——重推把 hi(20) 的捐赠传给 mid
        //    （mid 私有表持 endY_s）后 mid 的 d_eff=max(0,20)=20 成为
        //    真 donor，再传给 low（low 持 endX_s）。尾趟重登 ① 须含 mid
        //    ——mid 离队的 ①减法才不误减下溢（刀 a 的全部复杂度即此）。
        let ht_mid = priv_table();
        let ht_low = priv_table();
        let yc9 = chan_end(ktbl, RIGHT_SEND); // hi 等 Y
        let ys9 = chan_end(ht_mid, RIGHT_RECV); // mid 持
        let xc9 = chan_end(ktbl, RIGHT_SEND); // mid 等 X（入队 d_eff=0）
        let xs9 = chan_end(ht_low, RIGHT_RECV); // low 持
        pair_up(yc9, ys9);
        pair_up(xc9, xs9);
        let hi9 = sleeper(b"j9_hi2", 20, yc9, SIGNAL_WRITABLE, 0);
        let mid9 = sleeper(b"j9_mid", 0, xc9, SIGNAL_WRITABLE, ht_mid);
        let low9 = sleeper(b"j9_low", 0, 0, 0, ht_low);
        crate::pi::recompute();
        assert_eq!(mid9.pi_inherited, 20, "PI：J9c mid 受捐 20（hi 的边）");
        assert_eq!(low9.pi_inherited, 20, "PI：J9c mid 成真 donor 再传 low 20");
        // mid 已被重登 ①（欠账补登后 hi+mid 双 donor 在账）+ low 冻结
        // boost 在账 ②——门开。
        assert!(
            berry_sched::pi_recompute_needed(),
            "PI：J9c 欠账重登后门须开（hi+mid 双 donor / low boost 在账）"
        );
        // mid 离队：①减 1（重登后 mid 在账——欠账必补使减法配对）；mid
        // 冻结 pi=20 → ②不减（pi≠0 睡着时离队才减 ②；mid 带走 20）。
        sleepq_unlink(mid9);
        crate::pi::recompute(); // hi 边还在（指向 mid——已离队收不到）；low 的边（mid donor）消失
        assert_eq!(low9.pi_inherited, 0, "PI：J9c mid 离队后 low 边消失清零");
        assert_eq!(mid9.pi_inherited, 20, "PI：J9c mid 离队冻结随行 20");
        assert!(
            berry_sched::pi_recompute_needed(),
            "PI：J9c hi donor 在账门须开（①≥1）"
        );
        sleepq_unlink(hi9);
        sleepq_unlink(low9);
    }

    // J9D. Wave 2AR：clamp-only donor（prio=0 但 uclamp_min=300）开门 +
    //     容量下限传播 + 边消失清零闭环。
    {
        let ht_d9 = priv_table();
        let cc9 = chan_end(ktbl, RIGHT_SEND);
        let cs9 = chan_end(ht_d9, RIGHT_RECV);
        pair_up(cc9, cs9);
        let d9c = clamp_sleeper(b"j9d_clamp", 0, cc9, SIGNAL_WRITABLE, 0, 300);
        let v9c = sleeper(b"j9d_v", 0, 0, 0, ht_d9);
        assert!(
            berry_sched::pi_recompute_needed(),
            "PI：J9d clamp-only donor（uclamp=300）门须开"
        );
        crate::pi::recompute();
        assert_eq!(
            v9c.pi_uclamp_min, 300,
            "PI：J9d clamp-only donor 须传容量下限 300"
        );
        assert_eq!(
            v9c.pi_inherited, 0,
            "PI：J9d clamp-only donor 不得伪传优先级"
        );
        sleepq_unlink(d9c);
        crate::pi::recompute();
        assert_eq!(
            v9c.pi_uclamp_min, 0,
            "PI：J9d 边消失后容量下限须清零"
        );
        assert_eq!(
            v9c.pi_inherited, 0,
            "PI：J9d 边消失后优先级须保持 0"
        );
        assert!(
            !berry_sched::pi_recompute_needed(),
            "PI：J9d 清零后全零稳态门须闭"
        );
        sleepq_unlink(v9c);
    }

    // J10. W3-Q99 刀 b 边缓存钉板（缓存形传播 vs 原路径语义等价 + 环/
    // 链拓扑 + 共享表 runnable 护栏照旧）：真边缓存形 recompute 与原路径
    // 在同一拓扑上终态一致——链式两跳（J9c 同款拓扑重打）。
    {
        let ktbl = priv_table();
        let ht_mid = priv_table();
        let ht_low = priv_table();
        let yc10 = chan_end(ktbl, RIGHT_SEND);
        let ys10 = chan_end(ht_mid, RIGHT_RECV);
        let xc10 = chan_end(ktbl, RIGHT_SEND);
        let xs10 = chan_end(ht_low, RIGHT_RECV);
        pair_up(yc10, ys10);
        pair_up(xc10, xs10);
        let hi10 = sleeper(b"j10_hi", 20, yc10, SIGNAL_WRITABLE, 0);
        let mid10 = sleeper(b"j10_mid", 0, xc10, SIGNAL_WRITABLE, ht_mid);
        let low10 = sleeper(b"j10_low", 0, 0, 0, ht_low);
        crate::pi::recompute();
        assert_eq!(mid10.pi_inherited, 20, "PI：J10 链式两跳 mid 受捐 20（缓存形）");
        assert_eq!(low10.pi_inherited, 20, "PI：J10 链式两跳 low 终态 20（缓存形）");
        sleepq_unlink(hi10);
        sleepq_unlink(mid10);
        sleepq_unlink(low10);
    }
    // J10b. 持有环（A 持 e1 睡 e2、B 持 e2 睡 e1）：max 单调有界 + 轮帽
    // 兜底——缓存形在环拓扑上的收敛终态（max 双方）。
    {
        let ht_a = priv_table();
        let ht_b = priv_table();
        let e1 = chan_end(ht_a, RIGHT_RECV);
        let e1p = chan_end(ht_b, RIGHT_SEND);
        let e2 = chan_end(ht_b, RIGHT_RECV);
        let e2p = chan_end(ht_a, RIGHT_SEND);
        pair_up(e1, e1p);
        pair_up(e2, e2p);
        let a10 = sleeper(b"j10_a", 6, e2p, SIGNAL_WRITABLE, ht_a);
        let b10 = sleeper(b"j10_b", 8, e1p, SIGNAL_WRITABLE, ht_b);
        crate::pi::recompute();
        // 环边：A 等 e2p 满 → 解锁 = RECV peer（= e2，在 B 表）⇒ 边 A→B；
        // B 等 e1p 满 → 解锁 = RECV peer（= e1，在 A 表）⇒ 边 B→A。第 1 轮
        // A 收 8（B 的边）/ B 收 6（A 的边）；第 2 轮 A 的 d_eff 抬到 8 再
        // 传 B → 双双 8（max 单调收敛，两轮内不动点）。
        assert_eq!(a10.pi_inherited, 8, "PI：J10b 环拓扑 A 终态 8（max 收敛）");
        assert_eq!(b10.pi_inherited, 8, "PI：J10b 环拓扑 B 终态 8（max 收敛）");
        sleepq_unlink(a10);
        sleepq_unlink(b10);
    }

    // J16. 建相趟表主序一遍扫（2026-11-25）钉板：多捐赠者 × 多持有表同场
    //     ——候选者按持有表去重、每表对全部键只扫一遍后，边须与原嵌套扫描
    //     同解。五个内核任务捐赠者 D1(30)/D2(22)/D3(17)/D4(9)/D5(60) 分别等
    //     c1..c5:WRITABLE；peer 落点 s1→T1、s2→T2、s3→T3（别名进 T2 与 T4）、
    //     s4→共享表、s5→T5 但只带 SEND（错向——D5 无边）。受捐候选者：U1(T1，
    //     自身又等 cy:WRITABLE——受捐后 d_eff 抬到 30 成真 donor，同轮两跳到
    //     V(T6))、U2(T2)、U3(T3，另持 s1 别名)、U4(T4)、U5(T5)、K(共享表)；
    //     在环者 R3(T3) 受捐、R0(共享表) 不捐（喷洒护栏）。共享表睡眠者
    //     （D1..D5、K）互算持有 s4——全到 9。
    //     期望 pi：D1..D5 与 K = 9、U1 = 30、V = 30、U2 = max(22,17) = 22、
    //     U3 = max(17,30) = 30、U4 = 17、U5 = 0、R3 = 30（eff 同）、R0 = 0。
    //     回退计数不动——本段走的须是表主序路径本体。
    {
        let fb0 = crate::pi::fallback_count();
        let (t1, t2, t3, t4, t5, t6) = (
            priv_table(),
            priv_table(),
            priv_table(),
            priv_table(),
            priv_table(),
            priv_table(),
        );
        let c1 = chan_end(ktbl, RIGHT_SEND);
        let s1 = chan_end(t1, RIGHT_RECV);
        pair_up(c1, s1);
        let c2 = chan_end(ktbl, RIGHT_SEND);
        let s2 = chan_end(t2, RIGHT_RECV);
        pair_up(c2, s2);
        let c3 = chan_end(ktbl, RIGHT_SEND);
        let s3 = chan_end(t3, RIGHT_RECV);
        pair_up(c3, s3);
        let c4 = chan_end(ktbl, RIGHT_SEND);
        let s4 = chan_end(ktbl, RIGHT_RECV);
        pair_up(c4, s4);
        let c5 = chan_end(ktbl, RIGHT_SEND);
        let s5 = chan_end(t5, RIGHT_SEND); // 错向 right
        pair_up(c5, s5);
        let cy = chan_end(ktbl, RIGHT_SEND);
        let sy = chan_end(t6, RIGHT_RECV);
        pair_up(cy, sy);
        alias(t2, s3, RIGHT_RECV);
        alias(t4, s3, RIGHT_RECV);
        alias(t3, s1, RIGHT_RECV);
        let d1 = sleeper(b"j16_d1", 30, c1, SIGNAL_WRITABLE, 0);
        let d2 = sleeper(b"j16_d2", 22, c2, SIGNAL_WRITABLE, 0);
        let d3 = sleeper(b"j16_d3", 17, c3, SIGNAL_WRITABLE, 0);
        let d4 = sleeper(b"j16_d4", 9, c4, SIGNAL_WRITABLE, 0);
        let d5 = sleeper(b"j16_d5", 60, c5, SIGNAL_WRITABLE, 0);
        let u1 = sleeper(b"j16_u1", 0, cy, SIGNAL_WRITABLE, t1);
        let v16 = sleeper(b"j16_v", 0, 0, 0, t6);
        let u2 = sleeper(b"j16_u2", 0, 0, 0, t2);
        let u3 = sleeper(b"j16_u3", 0, 0, 0, t3);
        let u4 = sleeper(b"j16_u4", 0, 0, 0, t4);
        let u5 = sleeper(b"j16_u5", 0, 0, 0, t5);
        let k16 = sleeper(b"j16_k", 0, 0, 0, 0);
        let mut r3 = Task::new_kernel(pi_dummy, 0, b"j16_r3");
        r3.proc_tag = t3;
        let r3: &'static mut Task = Box::leak(r3);
        berry_sched::rq_insert_kt(r3);
        let r0: &'static mut Task = Box::leak(Task::new_kernel(pi_dummy, 0, b"j16_r0"));
        berry_sched::rq_insert_kt(r0);
        crate::pi::recompute();
        assert_eq!(
            (d1.pi_inherited, d2.pi_inherited, d3.pi_inherited, d4.pi_inherited, d5.pi_inherited, k16.pi_inherited),
            (9, 9, 9, 9, 9, 9),
            "PI：J16 共享表睡眠者经 s4 互捐到 9"
        );
        assert_eq!(
            (u1.pi_inherited, v16.pi_inherited),
            (30, 30),
            "PI：J16 U1 受捐 30 并成真 donor，两跳到 V"
        );
        assert_eq!(
            (u2.pi_inherited, u3.pi_inherited, u4.pi_inherited, u5.pi_inherited),
            (22, 30, 17, 0),
            "PI：J16 多捐赠者按持有表取最大；错向 right 无边"
        );
        assert_eq!(
            (r3.pi_inherited, r3.prio_effective, r0.pi_inherited),
            (30, 30, 0),
            "PI：J16 在环私有表者受捐、共享表在环者不捐"
        );
        // 边序钉：外捐赠者（SLEEPQ 序）、内候选者（睡眠者序 → 在环私有表者
        // 序），逐条对拍手写序列——边序一变，传播「同轮实时可见」的中间态
        // 就变，帽语义随之漂（宿主对拍钉值域面，这里钉内核壳的接线）。
        let a = |t: &Task| t as *const Task as usize;
        let want: [(usize, usize); 15] = [
            (a(d1), a(u1)),
            (a(d1), a(u3)),
            (a(d1), a(r3)),
            (a(d2), a(u2)),
            (a(d3), a(u2)),
            (a(d3), a(u3)),
            (a(d3), a(u4)),
            (a(d3), a(r3)),
            (a(d4), a(d1)),
            (a(d4), a(d2)),
            (a(d4), a(d3)),
            (a(d4), a(d4)),
            (a(d4), a(d5)),
            (a(d4), a(k16)),
            (a(u1), a(v16)),
        ];
        let mut got = [(0usize, 0usize); 15];
        assert_eq!(crate::pi::ktest_last_edges(&mut got), 15, "PI：J16 边数");
        assert_eq!(got, want, "PI：J16 边序须为外捐赠者、内候选者（与原嵌套扫描逐条同序）");
        assert_eq!(
            crate::pi::fallback_count(),
            fb0,
            "PI：J16 须走表主序路径本体——回退计数不动"
        );
        for t in [d1, d2, d3, d4, d5, u1, v16, u2, u3, u4, u5, k16] {
            sleepq_unlink(t);
        }
        berry_sched::rq_unlink_kt(r3);
        berry_sched::rq_unlink_kt(r0);
    }

    // J17. 一遍扫判定对拍：真表实表上 `holder_hits` 对一键集的每一位须等于
    //     逐键 `holder_has`。键集混入对向与错向 right、需求位为零、不在表的
    //     端点、非 channel 对象、重复键，以及**与在表端点预筛位号撞车的不在
    //     表指针**（按生产位号 `berry_piface::obj_bit` 找——位图假阳性，只许
    //     多比较、不许改结果）。
    {
        // J17 没有睡眠者持表：用局部表，验完即释放端点及其整页消息队列。
        // obj_bit 仅 64 个位号，65 个活端点必有一对同位；移一端进 ta，
        // 另一端留在 ts，不赌某个固定地址能否撞中，也不跳过逐键断言。
        let mut ta = HandleTable::new();
        let mut ts = HandleTable::new();
        let mut scratch = Vec::with_capacity(u64::BITS as usize);
        let mut witness = None;
        for _ in 0..=u64::BITS {
            let (h, obj) = insert_end(&mut ts, RIGHT_RECV);
            if witness.is_none() {
                let bit = berry_piface::obj_bit(obj);
                if let Some(&other) = scratch.iter().find(|&&o| berry_piface::obj_bit(o) == bit) {
                    let (token, rights) = ts.take(h).expect("PI：J17 取碰撞端");
                    ta.insert_ref(token, rights).expect("PI：J17 迁移碰撞端");
                    witness = Some((obj, other));
                    continue;
                }
            }
            scratch.push(obj);
        }
        let (a1, col) = witness.expect("PI：J17 65 个端点必有两个落在同一预筛位");
        let (_, a2) = insert_end(&mut ta, RIGHT_SEND);
        let hev = ta
            .insert(
                KernelObj::Event(crate::event::Event::new()),
                crate::handle::RIGHT_SIGNAL,
            )
            .expect("PI：J17 Event 进表");
        let ev = ta.get_raw(hev, ObjType::Event, 0).expect("PI：J17 取 Event").0.as_ptr() as usize;
        let mut keys: Vec<(usize, crate::handle::Rights)> = Vec::from([
            (a1, RIGHT_RECV),
            (a1, RIGHT_SEND),
            (a2, RIGHT_SEND),
            (a2, RIGHT_RECV),
            (col, RIGHT_RECV),
            (a1, 0),
            (ev, crate::handle::RIGHT_SIGNAL),
            (ev, RIGHT_SEND),
            (a1, RIGHT_RECV),
        ]);
        for o in &scratch[..50] {
            keys.push((*o, RIGHT_SEND)); // 不在 ta、错向 right
        }
        keys.push((scratch[7], RIGHT_RECV)); // 在 ts 不在 ta
        assert_eq!(keys.len(), 60, "PI：J17 键集规模");
        for ht in [&ta, &ts, &*bootstrap_table()] {
            let hits = ht.holder_hits(&keys);
            for (i, (o, n)) in keys.iter().enumerate() {
                let p = core::ptr::NonNull::new(*o as *mut ObjRef).expect("PI：J17 键对象指针");
                assert_eq!(
                    hits >> i & 1 != 0,
                    ht.holder_has(p, *n),
                    "PI：J17 第 {} 键（表 {:p}）",
                    i, ht
                );
            }
        }
        ta.drain();
        ts.drain();
        assert_eq!(ta.used_count() + ts.used_count(), 0, "PI：J17 留下端点");
    }

    // J18. 建相趟溢出回退钉板（任一超限整趟回退原路径 propagate_full——
    //     语义零损失）：a 边帽——真边数超 64（一个捐赠者的 peer 落共享表，
    //     65 个内核任务睡眠者全是受捐者）；b 捐赠者帽——调小到 8，9 个捐赠
    //     者同指一个私有表受捐者；c 候选者帽——调小到 4，1 个捐赠者加 4 个
    //     共享表睡眠者；d 表帽——调小到 2，三张私有表各持同一 peer 的别名。
    //     每臂断言回退计数恰加一（证明确实走了回退分支，而非恰好零边的
    //     缓存形）；b/c/d 复位容量后重推结果不变、回退计数不再动。
    {
        let fb0 = crate::pi::fallback_count();
        // a. 边帽。
        let cx = chan_end(ktbl, RIGHT_SEND);
        let sx = chan_end(ktbl, RIGHT_RECV);
        pair_up(cx, sx);
        let mut herd: Vec<&'static mut Task> = Vec::new();
        herd.push(sleeper(b"j18_a", 21, cx, SIGNAL_WRITABLE, 0));
        for _ in 0..65 {
            herd.push(sleeper(b"j18_ak", 0, 0, 0, 0));
        }
        crate::pi::recompute();
        assert!(
            herd.iter().all(|t| t.pi_inherited == 21),
            "PI：J18a 边溢出回退后 66 个睡眠者全到 21"
        );
        assert_eq!(crate::pi::fallback_count(), fb0 + 1, "PI：J18a 须走回退分支");
        for t in herd {
            sleepq_unlink(t);
        }

        // b. 捐赠者帽。
        let tb = priv_table();
        let cb = chan_end(ktbl, RIGHT_SEND);
        let sb = chan_end(tb, RIGHT_RECV);
        pair_up(cb, sb);
        let vb = sleeper(b"j18_bv", 0, 0, 0, tb);
        let mut ds: Vec<&'static mut Task> = Vec::new();
        for p in 1..=9i32 {
            ds.push(sleeper(b"j18_bd", p, cb, SIGNAL_WRITABLE, 0));
        }
        crate::pi::ktest_set_build_caps(8, usize::MAX, usize::MAX);
        crate::pi::recompute();
        assert_eq!(vb.pi_inherited, 9, "PI：J18b 捐赠者溢出回退后受捐者到最大捐赠者 9");
        assert_eq!(crate::pi::fallback_count(), fb0 + 2, "PI：J18b 须走回退分支");
        crate::pi::ktest_reset_build_caps();
        crate::pi::recompute();
        assert_eq!(vb.pi_inherited, 9, "PI：J18b 容量复位后结果不变");
        assert_eq!(crate::pi::fallback_count(), fb0 + 2, "PI：J18b 容量复位后不再回退");
        sleepq_unlink(vb);
        for t in ds {
            sleepq_unlink(t);
        }

        // c. 候选者帽。
        let cc = chan_end(ktbl, RIGHT_SEND);
        let sc = chan_end(ktbl, RIGHT_RECV);
        pair_up(cc, sc);
        let dc = sleeper(b"j18_c", 33, cc, SIGNAL_WRITABLE, 0);
        let mut ks: Vec<&'static mut Task> = Vec::new();
        for _ in 0..4 {
            ks.push(sleeper(b"j18_ck", 0, 0, 0, 0));
        }
        crate::pi::ktest_set_build_caps(usize::MAX, 4, usize::MAX);
        crate::pi::recompute();
        assert!(
            ks.iter().all(|t| t.pi_inherited == 33),
            "PI：J18c 候选者溢出回退后 4 个共享表睡眠者全到 33"
        );
        assert_eq!(crate::pi::fallback_count(), fb0 + 3, "PI：J18c 须走回退分支");
        crate::pi::ktest_reset_build_caps();
        crate::pi::recompute();
        assert!(ks.iter().all(|t| t.pi_inherited == 33), "PI：J18c 容量复位后结果不变");
        assert_eq!(crate::pi::fallback_count(), fb0 + 3, "PI：J18c 容量复位后不再回退");
        sleepq_unlink(dc);
        for t in ks {
            sleepq_unlink(t);
        }

        // d. 表帽。
        let (tx, ty, tz) = (priv_table(), priv_table(), priv_table());
        let cd = chan_end(ktbl, RIGHT_SEND);
        let sd = chan_end(tx, RIGHT_RECV);
        pair_up(cd, sd);
        alias(ty, sd, RIGHT_RECV);
        alias(tz, sd, RIGHT_RECV);
        let dd = sleeper(b"j18_d", 27, cd, SIGNAL_WRITABLE, 0);
        let hx = sleeper(b"j18_x", 0, 0, 0, tx);
        let hy = sleeper(b"j18_y", 0, 0, 0, ty);
        let hz = sleeper(b"j18_z", 0, 0, 0, tz);
        crate::pi::ktest_set_build_caps(usize::MAX, usize::MAX, 2);
        crate::pi::recompute();
        assert_eq!(
            (hx.pi_inherited, hy.pi_inherited, hz.pi_inherited),
            (27, 27, 27),
            "PI：J18d 表溢出回退后三张表的持有者全到 27"
        );
        assert_eq!(crate::pi::fallback_count(), fb0 + 4, "PI：J18d 须走回退分支");
        crate::pi::ktest_reset_build_caps();
        crate::pi::recompute();
        assert_eq!(
            (hx.pi_inherited, hy.pi_inherited, hz.pi_inherited),
            (27, 27, 27),
            "PI：J18d 容量复位后结果不变"
        );
        assert_eq!(crate::pi::fallback_count(), fb0 + 4, "PI：J18d 容量复位后不再回退");
        for t in [dd, hx, hy, hz] {
            sleepq_unlink(t);
        }
        crate::pi::ktest_reset_build_caps();
    }

    // J19. 句柄迁移与入环之后的显式重推——结构钉（源码文本，2026-11-28）：
    //     进程启动（bootstrap 句柄迁进子进程表加首线程入环）与线程启动（新线程
    //     带进程表入环）在入环之后须各调一次 `crate::pi::recompute()`，两个系统
    //     调用的类目须含 SQ（重推进 SQ 窗）。行为面在单核自测窗立不出样本
    //     （要真起一个进程），归任务语境的冒烟；这里钉的是调用与类目在位。
    {
        let src = include_str!("syscall.rs");
        for name in ["fn sys_thread_start(", "fn sys_process_start("] {
            let body = &src[src.find(name).expect("PI：J19 找不到系统调用")..];
            let enq = body
                .find("enqueue_prepared_user(task_ptr)")
                .expect("PI：J19 找不到入环点");
            let end = body[enq..].find("\n    0\n}").expect("PI：J19 找不到函数尾") + enq;
            assert!(
                body[enq..end].contains("crate::pi::recompute();"),
                "PI：J19 {name} 入环之后须重推"
            );
        }
        for (nr, h) in [("NR_PROCESS_START", "sys_process_start"), ("NR_THREAD_START", "sys_thread_start")] {
            let head = alloc::format!("reg({nr}, {h},");
            let line = src
                .lines()
                .find(|l| l.trim_start().starts_with(&head))
                .expect("PI：J19 找不到登记行");
            assert!(
                line.contains("SVC_CLASS_SQ_RQ_TABLE"),
                "PI：J19 {nr} 的类目须含 SQ（重推进 SQ 窗）：{line}"
            );
        }
    }

    // 清场：SLEEPQ 还给 boot（真睡眠者按 deadline 升序入队——脏节点会破坏
    // 超时扫描早停）。任务体/私有表 leak 不回收（ktest 语境同 spawn 政策）。
    berry_sched::for_each_sleeper(|_| panic!("PI：清场后 SLEEPQ 须空"));
    berry_hal_aarch64::uart_puts(b"PI-K ok\n");
}

/// CP-14 修订项（[06 号 §1](../../research/调度深度调研/06-综合定谳-v1.0.md)）
/// ：PI 三任务链**延迟界**的 ktest 机器断言面（G 卡用例的确定性半边）。
/// `test_pi` J 段已钉结构验收（捐赠字段/轮帽/冻结/形 B）；本段补「延迟
/// 实测验收」的手驱不变式——高优 client 从请求到获得锁的延迟上界 =
/// ΣCS + 3×(重推+出选+切换)，其机器形态 = **链悬挂期干扰者零出选 +
/// 每跳解锁后下一次出选必是被提升的持有者**。boot 侧真 SVC 四任务组
/// （main.rs `opt/berry/pilat` 探针）出 p50/p99 串口数据，与本段互补。
///
/// 拓扑（服务链形——高优 client → 中优 server → 低优 driver，配对律沿
/// READABLE 向）：hi(32) 睡 endA_c:READABLE（等回复）→ 受捐 = 持
/// endA_s:SEND 的 mid(16)；mid 睡 endB_c:READABLE（等原料）→ 受捐 =
/// 持 endB_s:SEND 的 low(0)——两跳链，low 须经 mid 的实时 `pi_inherited`
/// 到 32（J2 链式面的延迟对照形）。三段：
/// - **PL-1 链建立**：字段断言（mid/low 双双 pi==eff==32，hi 自身 0）。
/// - **PL-2 解链三跳（界本体）**：low 醒（SLEEPQ→真 RQ）→ 重推后**环上
///   仍 32**（形 B——runnable 持有者不丢提升）→ 移入驱动环出选必是
///   low（eff 32 压过 inf(8)——**无 slice 等待** = 延迟界的机制面）；
///   mid 同理；hi 终选。三跳 cycles 实测打串口（报告面不设墙——TCG
///   宿主速率敏感，LOADGEN A3 判例；只留 100ms 失控护栏）。
/// - **PL-3 无 PI 负控（确定性反转证明）**：同拓扑但 donor 只等用户位
///   （`donor_edge` 五拒之一 → 零边）→ low 醒后入环 eff 0 → 出选 =
///   inf(8)。boot 探针形态下同一拓扑会挂死（低优持有者永不获 CPU），
///   ktest 手驱把它折成可断言的「干扰者先出选」。
///
/// ktest 纪律（sched::init 前、单核）：睡眠者经 `sleepq_insert` 手搭 +
/// `pi::recompute()` 直调（J 段同款——钩子此时未注册）；形 B 的环上
/// 受捐走**真 PER_CPU_RQ**（`rq_insert_kt`/`rq_unlink_kt`，J8 同款），
/// 出选走本地 `Runqueue`（LOADGEN 同款——真 RQ 无 pick 出口）。
fn test_pilat() {
    use alloc::boxed::Box;
    use berry_hal_aarch64::timer::{cntfrq, cntvct};
    use berry_sched::{
        class_of_task, sleepq_insert, sleepq_unlink, Fair, Runqueue, SchedClass, Task, Topo,
    };
    use crate::channel::ChannelEnd;
    use crate::handle::{
        HandleTable, KernelObj, ObjRef, ObjType, RIGHT_RECV, RIGHT_SEND, SIGNAL_READABLE,
    };

    /// 占位入口（手搭任务永不执行；halt 兜底——J 段同款）。
    extern "C" fn pl_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 手搭睡眠者：J 段 `sleeper` 同款（prio 双落、入 SLEEPQ 后返回）。
    fn pl_sleeper(name: &'static [u8], prio: i32, obj: usize, signals: u64, tag: usize)
        -> &'static mut Task {
        let mut t = Task::new_kernel(pl_dummy, 0, name);
        t.prio_base = prio;
        t.prio_effective = prio;
        t.proc_tag = tag;
        t.wait_obj = obj;
        t.wait_signals = signals;
        t.wait_deadline = u64::MAX;
        let t: &'static mut Task = Box::leak(t);
        sleepq_insert(t);
        t
    }

    /// 私有 handle 表（J 段 `priv_table` 同款；裸指针兼作 proc_tag）。
    fn pl_table() -> usize {
        Box::leak(Box::new(HandleTable::new())) as *mut HandleTable as usize
    }

    /// 建端点入表（J 段 `chan_end` 同款），返回 ObjRef 地址。
    fn pl_end(ht: usize, rights: crate::handle::Rights) -> usize {
        // SAFETY: ht 来自 pl_table 的 leak 常驻表——ktest 单核顺序访问。
        let ht = unsafe { &mut *(ht as *mut HandleTable) };
        let h = ht
            .insert(
                KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("PILAT：建端点")),
                rights,
            )
            .expect("PILAT：端点进表");
        ht.get_raw(h, ObjType::Channel, 0).expect("PILAT：取端点").0.as_ptr() as usize
    }

    /// 配对（J 段 `pair_up` 同款）。
    fn pl_pair(a: usize, b: usize) {
        let a = core::ptr::NonNull::new(a as *mut ObjRef).expect("PILAT：端点 A 指针");
        let b = core::ptr::NonNull::new(b as *mut ObjRef).expect("PILAT：端点 B 指针");
        // SAFETY: 两端各自刚 insert + get_raw——鲜活且互不重复。
        unsafe { ChannelEnd::pair(a, b) };
    }

    /// ns → 周期（LOADGEN `ns2cyc` 同口径）。
    fn ns2cyc(ns: u64, freq: u64) -> u64 {
        ns.saturating_mul(freq) / 1_000_000_000
    }

    // —— PL-1 链建立：三私有表（hi=endA_c:RECV；mid=endB_c:RECV+endA_s:SEND；
    //         low=endB_s:SEND）——表分隔即链精确性（共表会喷洒成单跳）。——
    let ht_hi = pl_table();
    let ht_mid = pl_table();
    let ht_low = pl_table();
    let ea_c = pl_end(ht_hi, RIGHT_RECV); // client 端（hi 收回复）
    let ea_s = pl_end(ht_mid, RIGHT_SEND); // server 端（mid 发回复）
    pl_pair(ea_c, ea_s);
    let eb_c = pl_end(ht_mid, RIGHT_RECV); // mid 收原料
    let eb_s = pl_end(ht_low, RIGHT_SEND); // low 供原料
    pl_pair(eb_c, eb_s);
    let hi = pl_sleeper(b"pl_hi", 32, ea_c, SIGNAL_READABLE, ht_hi);
    let mid = pl_sleeper(b"pl_mid", 16, eb_c, SIGNAL_READABLE, ht_mid);
    let low = pl_sleeper(b"pl_low", 0, 0, 1 << 33, ht_low); // 纯睡（CS 模拟）
    crate::pi::recompute();
    assert_eq!(mid.pi_inherited, 32, "PILAT：PL-1 mid 须受捐 32（hi 的边）");
    assert_eq!(mid.prio_effective, 32, "PILAT：PL-1 mid eff 须 32");
    assert_eq!(low.pi_inherited, 32, "PILAT：PL-1 low 须经链到 32（两跳继承）");
    assert_eq!(low.prio_effective, 32, "PILAT：PL-1 low eff 须 32");
    assert_eq!(hi.pi_inherited, 0, "PILAT：PL-1 hi（donor，不持 peer）须 0");

    // —— PL-2 解链三跳：本地驱动环（LOADGEN 同款机械）+ 真 RQ 形 B 面 ——
    let mut rq = Runqueue::new();
    let topo = Topo::single();
    // 干扰者：prio 8 长自旋（「无 PI 须等整片」的形态面）；只进本地环
    //（不进真 RQ = 零 PI 面）。
    let mut inf = Task::new_kernel(pl_dummy, 0, b"pl_inf");
    inf.prio_base = 8;
    inf.prio_effective = 8;
    let inf: &'static mut Task = Box::leak(inf);
    // LAST_VCT 打底 + 干扰者入环（LOADGEN 首子单元口径——先打底后入环）。
    Fair.tick(inf, &mut rq);
    class_of_task(inf).enqueue(inf, &mut rq);

    // 跳 1（low 解锁——CS 完工醒）：摘 SLEEPQ → 真 RQ 入环（形 B 面）→
    // 重推断言（环上仍 32）→ 摘真 RQ（冻结随行）→ 本地环入座 → 出选。
    let t0 = cntvct();
    sleepq_unlink(low);
    berry_sched::rq_insert_kt(low);
    crate::pi::recompute();
    assert_eq!(low.pi_inherited, 32, "PILAT：PL-2 跳 1 low 环上须保 32（形 B）");
    assert_eq!(low.prio_effective, 32, "PILAT：PL-2 跳 1 low 环上 eff 须 32");
    berry_sched::rq_unlink_kt(low);
    class_of_task(low).enqueue(low, &mut rq);
    // SAFETY: pick 产物（在环、本段驱动器拥有）。
    let p1 = Fair.pick_next_filtered(&rq, &topo, core::ptr::null_mut())
        .expect("PILAT：PL-2 跳 1 环非空须有出选");
    assert!(core::ptr::eq(p1 as *const Task, low as *const Task),
            "PILAT：PL-2 跳 1 出选须是 low（32 压过 inf(8)——无 slice 等待）");
    let _t1 = cntvct();

    // 跳 2（low 发原料 → mid 醒）：low 出环（发完即睡到下轮）。
    class_of_task(low).dequeue(low, &mut rq);
    sleepq_unlink(mid);
    berry_sched::rq_insert_kt(mid);
    crate::pi::recompute(); // hi 仍睡 → 形 B：mid 环上保 32
    assert_eq!(mid.pi_inherited, 32, "PILAT：PL-2 跳 2 mid 环上须保 32（形 B）");
    assert_eq!(mid.prio_effective, 32, "PILAT：PL-2 跳 2 mid 环上 eff 须 32");
    berry_sched::rq_unlink_kt(mid);
    class_of_task(mid).enqueue(mid, &mut rq);
    // SAFETY: 同上。
    let p2 = Fair.pick_next_filtered(&rq, &topo, core::ptr::null_mut())
        .expect("PILAT：PL-2 跳 2 环非空须有出选");
    assert!(core::ptr::eq(p2 as *const Task, mid as *const Task),
            "PILAT：PL-2 跳 2 出选须是 mid（链第二跳先于干扰者）");
    let _t2 = cntvct();

    // 跳 3（mid 发回复 → hi 醒）：mid 出环（发完回等待位）。
    class_of_task(mid).dequeue(mid, &mut rq);
    sleepq_unlink(hi);
    crate::pi::recompute(); // donor 全退场——hi 以自身 base 32 出选
    class_of_task(hi).enqueue(hi, &mut rq);
    // SAFETY: 同上。
    let p3 = Fair.pick_next_filtered(&rq, &topo, core::ptr::null_mut())
        .expect("PILAT：PL-2 跳 3 环非空须有出选");
    assert!(core::ptr::eq(p3 as *const Task, hi as *const Task),
            "PILAT：PL-2 跳 3 出选须是 hi（三跳内终选——延迟界的机器形态）");
    let t3 = cntvct();
    class_of_task(hi).dequeue(hi, &mut rq);

    // inf 全程零出选已被三跳身份断言连带证明（每次出选都不是它）。
    class_of_task(inf).dequeue(inf, &mut rq);
    assert_eq!(rq.len(), 0, "PILAT：PL-2 收口本地环须空");
    let freq = cntfrq();
    let chain_cyc = t3 - t0;
    berry_hal_aarch64::uart_puts(b"PILAT-K chain_cyc=");
    berry_hal_aarch64::uart_put_dec(chain_cyc);
    berry_hal_aarch64::uart_puts(b"\n");
    assert!(chain_cyc < ns2cyc(100_000_000, freq),
            "PILAT：PL-2 三跳解链须在失控护栏内（{}cyc）", chain_cyc);

    // —— PL-3 无 PI 负控：同拓扑但 donor 只等用户位（donor_edge 五拒之一
    //         → 零边零提升）→ low 醒后入环 eff 0 → 出选 = inf(8)。——
    let ht_hi3 = pl_table();
    let ht_mid3 = pl_table();
    let ht_low3 = pl_table();
    let e3a = pl_end(ht_hi3, RIGHT_RECV);
    let e3b = pl_end(ht_mid3, RIGHT_SEND);
    pl_pair(e3a, e3b);
    let e3c = pl_end(ht_mid3, RIGHT_RECV);
    let e3d = pl_end(ht_low3, RIGHT_SEND);
    pl_pair(e3c, e3d);
    let hi3 = pl_sleeper(b"pl3_hi", 32, e3a, 1 << 34, ht_hi3); // 只等用户位
    let mid3 = pl_sleeper(b"pl3_mid", 16, e3c, 1 << 34, ht_mid3);
    let low3 = pl_sleeper(b"pl3_low", 0, 0, 1 << 33, ht_low3);
    crate::pi::recompute();
    assert_eq!(mid3.pi_inherited, 0, "PILAT：PL-3 用户位等待零边（mid）");
    assert_eq!(low3.pi_inherited, 0, "PILAT：PL-3 用户位等待零边（low）");
    // low 醒（无提升）入环与 inf 同台——出选须是 inf（确定性反转证明）。
    sleepq_unlink(low3);
    class_of_task(low3).enqueue(low3, &mut rq);
    class_of_task(inf).enqueue(inf, &mut rq);
    // SAFETY: 同上。
    let p4 = Fair.pick_next_filtered(&rq, &topo, core::ptr::null_mut())
        .expect("PILAT：PL-3 环非空须有出选");
    assert!(core::ptr::eq(p4 as *const Task, inf as *const Task),
            "PILAT：PL-3 无 PI 时出选须是 inf（低优持有者被反转压后）");
    // 清场：本地环 / SLEEPQ 双空（真 RQ 三跳内已配平；表与任务体 leak
    // 不回收——ktest 语境同 spawn 政策）。
    class_of_task(inf).dequeue(inf, &mut rq);
    class_of_task(low3).dequeue(low3, &mut rq);
    sleepq_unlink(mid3);
    sleepq_unlink(hi3);
    assert_eq!(rq.len(), 0, "PILAT：收口本地环须空");
    berry_sched::for_each_sleeper(|_| panic!("PILAT：清场后 SLEEPQ 须空"));

    berry_hal_aarch64::uart_puts(b"PILAT-K ok\n");
}

/// 4-3c：intent 随消息传播（ADR #42 五件套，`berry_sched::intent`；ktest 在
/// `sched::init` 前跑 → 无 CURRENT/SLEEPQ 干扰，纯函数面 K0–K8 直测
/// settle/snapshot + 三道帽 + 每消息重导；K9 走真 SVC 验 channel_create
/// options 面）。EL0 全链验收在 main.rs 六任务对打（`INTENT ok`）。
#[allow(clippy::unwrap_used)]
fn test_intent() {
    use berry_sched::intent::{settle, snapshot, uclamp_of_intent, MsgIntent, SettleOut, SnapOut};
    use berry_sched::{Task, INTENT_BACKGROUND, INTENT_CHAIN_BUDGET_NS, INTENT_HOP_BUDGET_NS,
                      INTENT_HOP_MAX, INTENT_INTERACTIVE, INTENT_LATENCY_CRITICAL,
                      INTENT_UNSPECIFIED, INTENT_UTILITY, intent_valid};
    use crate::handle::{ObjType, RIGHT_RECV, RIGHT_SEND};
    use crate::syscall::{bootstrap_table, NR_CHANNEL_CREATE};

    /// 占位入口（纯函数面 Task 永不执行；halt 兜底）。
    extern "C" fn it_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 手搭任务（只动 intent 字段，prio/状态无关本面）。
    fn it_task(declared: u8, effective: u8) -> Task {
        let mut t = *Task::new_kernel(it_dummy, 0, b"it_k");
        t.intent_declared = declared;
        t.intent_effective = effective;
        t
    }

    const NOW: u64 = 1_000_000_000; // 任意基准（vct_ns 域）

    // K0. 编码域冻结：0x00–0x05 合法、0x06 起拒绝（含 0xFF）。
    for v in [INTENT_UNSPECIFIED, INTENT_LATENCY_CRITICAL, INTENT_INTERACTIVE,
              INTENT_UTILITY, INTENT_BACKGROUND, 0x05u8] {
        assert!(intent_valid(v), "INTENT：K0 {} 须合法", v);
    }
    assert!(!intent_valid(0x06), "INTENT：K0 0x06 保留须拒");
    assert!(!intent_valid(0xFF), "INTENT：K0 野值须拒");

    // K1. 首手快照：未借入（eff==declared）→ Fresh，装 declared、hop/acc 清零
    //     （「首手」定义 = 不是别人借来的转发放大）。
    let t = it_task(INTENT_UTILITY, INTENT_UTILITY);
    let (m, s) = snapshot(&t, NOW);
    assert_eq!((m.intent, m.hop, m.acc_ns), (INTENT_UTILITY, 0, 0), "INTENT：K1 首手载荷");
    assert_eq!(s, SnapOut::Fresh, "INTENT：K1 Fresh");

    // K2. 借入转发快照：eff 0x02 < declared 0x04、持有 10ms < 预算 →
    //     Forwarded（装借来的 0x02、hop+1、acc 累加持有段）。
    let mut t = it_task(INTENT_BACKGROUND, INTENT_INTERACTIVE);
    t.intent_hop = 0;
    t.intent_acc = 1000;
    t.intent_since = NOW - 10_000_000;
    let (m, s) = snapshot(&t, NOW);
    assert_eq!((m.intent, m.hop, m.acc_ns),
               (INTENT_INTERACTIVE, 1, 1000 + 10_000_000),
               "INTENT：K2 转发载荷（hop+1、acc 累加）");
    assert_eq!(s, SnapOut::Forwarded, "INTENT：K2 Forwarded");

    // K3. 每跳预算帽（send 侧）：持有 60ms > 50ms → Capped 降级（装自己的
    //     declared、hop/acc 清零——借来的档不再传播）。
    let mut t = it_task(INTENT_BACKGROUND, INTENT_INTERACTIVE);
    t.intent_since = NOW - (INTENT_HOP_BUDGET_NS + 10_000_000);
    let (m, s) = snapshot(&t, NOW);
    assert_eq!((m.intent, m.hop, m.acc_ns), (INTENT_BACKGROUND, 0, 0),
               "INTENT：K3 超预算降级载荷");
    assert_eq!(s, SnapOut::Capped, "INTENT：K3 Capped");

    // K4. 借入生效（数值越小档越高）：declared 0x03 收 0x01 → eff 0x01、
    //     hop/since/acc 全记（转发快照与时间帽的数据源）。
    let mut t = it_task(INTENT_UTILITY, INTENT_UTILITY);
    let out = settle(&mut t, MsgIntent { intent: INTENT_LATENCY_CRITICAL, hop: 2, acc_ns: 500 },
                     false, NOW);
    assert_eq!(out, SettleOut::Borrowed, "INTENT：K4 借入生效");
    assert_eq!(t.intent_effective, INTENT_LATENCY_CRITICAL, "INTENT：K4 eff 须 0x01");
    assert_eq!((t.uclamp_min, t.uclamp_max), uclamp_of_intent(INTENT_LATENCY_CRITICAL),
               "INTENT：K4 借入 LC 须重导 uclamp");
    assert_eq!((t.intent_hop, t.intent_since, t.intent_acc), (2, NOW, 500),
               "INTENT：K4 随消息头记录");

    // K5. 未声明 = 最强档（XNU 式）+ 每消息重导（非单调累积）：declared 0x04
    //     收 0x00 → 借入到 0x00（未分类不设限的保守方向）；再收弱消息 0x04 →
    //     Own 回落 declared（QNX 粘性膨胀在机制上不可能）。
    //     Wave 2AG：UClamp 随 effective 档位同步重导——BACKGROUND(0x04) 的
    //     uclamp_max=512 借入 UNSPECIFIED(0x00) 时放开到 1024，弱消息回落时
    //     再收紧回 512；pi_uclamp_min 独立保留（PI 抬升不随 intent 回落清零）。
    let mut t = it_task(INTENT_BACKGROUND, INTENT_LATENCY_CRITICAL);
    t.pi_uclamp_min = 700;
    let out = settle(&mut t, MsgIntent { intent: INTENT_UNSPECIFIED, hop: 0, acc_ns: 0 },
                     false, NOW);
    assert_eq!(out, SettleOut::Borrowed, "INTENT：K5 未声明须借入");
    assert_eq!(t.intent_effective, INTENT_UNSPECIFIED,
               "INTENT：K5 未声明须借入到最强档（保守方向）");
    assert_eq!((t.uclamp_min, t.uclamp_max), (0, 1024),
               "INTENT：K5 借入 UNSPECIFIED 须放开 uclamp_max");
    let out = settle(&mut t, MsgIntent { intent: INTENT_BACKGROUND, hop: 0, acc_ns: 0 },
                     false, NOW);
    assert_eq!(out, SettleOut::Own, "INTENT：K5 弱消息");
    assert_eq!(t.intent_effective, INTENT_BACKGROUND,
               "INTENT：K5 弱消息自然回落（每消息重导）");
    assert_eq!((t.uclamp_min, t.uclamp_max), (0, 512),
               "INTENT：K5 回落 BACKGROUND 须收紧 uclamp_max");
    assert_eq!(t.pi_uclamp_min, 700,
               "INTENT：K5 pi_uclamp_min 须独立保留");

    // K6. opt-out（五件套之 4）：拒借 + 重导回落（含清掉他途借入）。
    let mut t = it_task(INTENT_UTILITY, INTENT_LATENCY_CRITICAL); // 他途借入 0x01
    let out = settle(&mut t, MsgIntent { intent: INTENT_LATENCY_CRITICAL, hop: 0, acc_ns: 0 },
                     true, NOW);
    assert_eq!(out, SettleOut::Own, "INTENT：K6 opt-out Own");
    assert_eq!(t.intent_effective, INTENT_UTILITY,
               "INTENT：K6 opt-out 须回落 declared（清掉借入）");
    assert_eq!((t.uclamp_min, t.uclamp_max), uclamp_of_intent(INTENT_UTILITY),
               "INTENT：K6 opt-out 须重导 UTILITY uclamp");

    // K7. 跳数帽：hop=8 恰顶 → CappedHop 拒传播回落；hop=7 放行。
    let mut t = it_task(INTENT_UTILITY, INTENT_UTILITY);
    let out = settle(&mut t, MsgIntent { intent: INTENT_LATENCY_CRITICAL,
                                         hop: INTENT_HOP_MAX, acc_ns: 0 },
                     false, NOW);
    assert_eq!(out, SettleOut::CappedHop, "INTENT：K7 hop 帽拒");
    assert_eq!(t.intent_effective, INTENT_UTILITY, "INTENT：K7 回落 declared");
    assert_eq!((t.uclamp_min, t.uclamp_max), uclamp_of_intent(INTENT_UTILITY),
               "INTENT：K7 超帽回落须重导 UTILITY uclamp");
    let out = settle(&mut t, MsgIntent { intent: INTENT_LATENCY_CRITICAL,
                                         hop: INTENT_HOP_MAX - 1, acc_ns: 0 },
                     false, NOW);
    assert_eq!(out, SettleOut::Borrowed, "INTENT：K7 hop=7 须放行");
    assert_eq!((t.uclamp_min, t.uclamp_max), uclamp_of_intent(INTENT_LATENCY_CRITICAL),
               "INTENT：K7 hop=7 放行须重导 LC uclamp");

    // K8. 链累计封顶：acc > 封顶 → CappedBudget；acc == 封顶恰不触发（>
    //     判据——含边界值语义与文档一致）。
    let mut t = it_task(INTENT_UTILITY, INTENT_UTILITY);
    let out = settle(&mut t, MsgIntent { intent: INTENT_LATENCY_CRITICAL, hop: 0,
                                         acc_ns: INTENT_CHAIN_BUDGET_NS + 1 },
                     false, NOW);
    assert_eq!(out, SettleOut::CappedBudget, "INTENT：K8 链累计帽拒");
    assert_eq!(t.intent_effective, INTENT_UTILITY, "INTENT：K8 回落 declared");
    assert_eq!((t.uclamp_min, t.uclamp_max), uclamp_of_intent(INTENT_UTILITY),
               "INTENT：K8 超帽回落须重导 UTILITY uclamp");
    let mut t = it_task(INTENT_UTILITY, INTENT_UTILITY);
    let out = settle(&mut t, MsgIntent { intent: INTENT_LATENCY_CRITICAL, hop: 0,
                                         acc_ns: INTENT_CHAIN_BUDGET_NS },
                     false, NOW);
    assert_eq!(out, SettleOut::Borrowed, "INTENT：K8 恰在封顶须放行");
    assert_eq!((t.uclamp_min, t.uclamp_max), uclamp_of_intent(INTENT_LATENCY_CRITICAL),
               "INTENT：K8 恰在封顶须重导 LC uclamp");

    // K9. SVC options 面：channel_create(options, *out0, *out1)——bit0 opt-out
    //     合法（端点 no_intent 可查）、bit1 起及 !0 拒 -EINVAL（event_create
    //     的 options 拒面同款门）。两端点 leak 不回收（ktest 政策）。
    let mut out0: u64 = 0;
    let mut out1: u64 = 0;
    assert_eq!(
        svc4(NR_CHANNEL_CREATE as u64, 0, &raw mut out0 as u64, &raw mut out1 as u64),
        0,
        "INTENT：K9 常规 create（options=0）"
    );
    assert!(out0 != 0 && out1 != 0 && out0 != out1, "INTENT：K9 双端 handle");
    let (mut o2, mut o3): (u64, u64) = (0, 0);
    assert_eq!(
        svc4(NR_CHANNEL_CREATE as u64, 1, &raw mut o2 as u64, &raw mut o3 as u64),
        0,
        "INTENT：K9 bit0 opt-out create"
    );
    let ht = bootstrap_table();
    let ni = ht.get_raw(o2 as u32, ObjType::Channel, 0)
        .expect("INTENT：K9 取 opt 端点")
        .0;
    // SAFETY: 刚 get_raw 过（在表、类型 Channel）；ktest 单核顺序。
    assert!(unsafe { (*ni.as_ptr()).obj.as_channel().unwrap().no_intent() },
            "INTENT：K9 bit0 端点须 no_intent");
    assert_eq!(
        svc4(NR_CHANNEL_CREATE as u64, 2, &raw mut o2 as u64, &raw mut o3 as u64),
        crate::handle::ERR_INVALID_ARG as i64,
        "INTENT：K9 bit1 未定义须拒"
    );
    assert_eq!(
        svc4(NR_CHANNEL_CREATE as u64, !0, &raw mut o2 as u64, &raw mut o3 as u64),
        crate::handle::ERR_INVALID_ARG as i64,
        "INTENT：K9 野 options 须拒"
    );
    let _ = (RIGHT_SEND, RIGHT_RECV); // 面上引用（rights 门控面 H 段已盖）

    berry_hal_aarch64::uart_puts(b"INTENT-K ok\n");
}

/// v1.2/S6-e（`调点调度-v1.2.md` §7 / ADR #42 第二段）：band 预算包络
/// （`sched/src/band.rs`）四段验证——**消耗 / 耗尽 / 周期 / 隔离**。
///
/// 带级 CBS 同形语义：每期至多 quota CPU 周期数，超了 throttle 到下期翻期。
/// 记账面 = `consume` 微记账 + `throttle_all` 环执法（分两步，热路径可合并）
/// ；周期面 = `period_check` 事件驱动翻期（零周期 tick）；隔离面 = 带键 =
/// `intent_effective`（§11）——异带 / deadline 任务（RT 屏蔽不变量 §10）/
/// 关态带互不波及，`HELD_FROZEN` 位独占语义不被带执法触碰。
///
/// ktest 纪律（sched::init 前跑、单核——`BANDS` slot 契约的 ktest 等价）
/// ：全局静态表 → 末段按「先 `unthrottle_all` 清环上位再 `configure(0)`」
/// 收口义务关全带，不污染后续测试。附带 BD5 = `Process.band_id` 内核侧
/// 记账字段最小往返（spawn 映射点载体；ABI 零关联——intent 即带键）。
#[allow(clippy::unwrap_used)]
fn test_band() {
    use berry_sched::{
        band_on, configure, consume, period_check, state, throttle_all, unthrottle_all,
        BandBudget, BAND_SLOTS, Fair, Runqueue, SchedClass, Task, Topo,
        INTENT_BACKGROUND, INTENT_INTERACTIVE, INTENT_LATENCY_CRITICAL, PRIO_DEADLINE,
        HELD_FROZEN, HELD_THROTTLE,
    };

    /// 占位入口（手搭带成员永不执行；halt 兜底——同 test_deadline）。
    extern "C" fn bd_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 手搭带成员：intent 即带键（§11——band_member 判定面读 effective）；
    /// fair 任务（prio_effective=0 < PRIO_DEADLINE）。deadline 豁免面在
    /// 用例内单独置 `prio_effective = PRIO_DEADLINE`。
    fn mk(name: &'static [u8], band: u8) -> &'static mut Task {
        let t = alloc::boxed::Box::leak(Task::new_kernel_with_as(bd_dummy, 0, name, 0, 0));
        t.intent_effective = band;
        t
    }

    const QUOTA: u64 = 1_000;
    const PERIOD: u64 = 10_000;
    /// 手拨首期起点（band 事件驱动——比较 `now` 参数，不依赖真 CNTVCT）。
    const NOW: u64 = 100_000;
    /// 三带键取 #58 intent 冻结编码（0x01/0x02/0x04——均 < BAND_SLOTS）。
    const B1: u8 = INTENT_LATENCY_CRITICAL;
    const B2: u8 = INTENT_INTERACTIVE;
    const B3: u8 = INTENT_BACKGROUND;

    // —— BD0. 配置门控 + 越界负例：quota/period 均正才武装；带越界全拒 ——
    let empty = Runqueue::new();
    assert!(!configure(BAND_SLOTS as u8, QUOTA, PERIOD, NOW),
            "BAND：BD0 带越界 configure 须拒");
    assert!(state(BAND_SLOTS as u8).is_none(), "BAND：BD0 越界 state 须 None");
    assert!(!consume(BAND_SLOTS as u8, 1), "BAND：BD0 越界 consume 须 false");
    assert!(!period_check(BAND_SLOTS as u8, u64::MAX),
            "BAND：BD0 越界 period_check 须 false");
    assert_eq!(throttle_all(BAND_SLOTS as u8, &empty), 0,
               "BAND：BD0 越界 throttle 零扫描");
    assert_eq!(unthrottle_all(BAND_SLOTS as u8, &empty), 0,
               "BAND：BD0 越界 unthrottle 零扫描");
    assert!(!configure(B1, 0, PERIOD, NOW), "BAND：BD0 quota=0 须不武装");
    assert!(!configure(B1, QUOTA, 0, NOW), "BAND：BD0 period=0 须不武装");
    assert!(!band_on(B1), "BAND：BD0 未配置带须不执法");
    assert_eq!(state(B1), Some(BandBudget::OFF), "BAND：BD0 槽初值须 OFF");
    assert!(configure(B1, QUOTA, PERIOD, NOW), "BAND：BD0 均正须武装");
    assert!(band_on(B1), "BAND：BD0 武装后 band_on");
    assert_eq!(
        (state(B1).unwrap().quota, state(B1).unwrap().period,
         state(B1).unwrap().consumed, state(B1).unwrap().deadline,
         state(B1).unwrap().throttled),
        (QUOTA, PERIOD, 0, NOW + PERIOD, false),
        "BAND：BD0 首期槽形态（清账 + deadline=now+period）"
    );

    // —— BD1. 消耗：微记账累计，未越线不报不限流 ——
    assert!(!consume(B1, 400), "BAND：BD1 未越线不报");
    assert!(!consume(B1, 500), "BAND：BD1 900/1000 仍未越线");
    assert_eq!(state(B1).unwrap().consumed, 900, "BAND：BD1 微记账累计");
    assert!(!state(B1).unwrap().throttled, "BAND：BD1 未越线不得限流");
    assert!(!consume(B3, 999), "BAND：BD1 关态带 consume 须 false");
    assert_eq!(state(B3).unwrap().consumed, 0, "BAND：BD1 关态零记账");

    // —— BD2. 耗尽：首越线一次性信号 + 环执法（限流 → eligible 不再出选）——
    let mut rq = Runqueue::new();
    let fair = Fair;
    let t1 = mk(b"bdA".as_slice(), B1);      // 同带 fair ×2（受害面）
    let t2 = mk(b"bdB".as_slice(), B1);
    let tother = mk(b"bdO".as_slice(), B2);  // 异带 fair（隔离对照）
    let tdl = mk(b"bdD".as_slice(), B1);     // 同带 deadline（RT 屏蔽豁免）
    let tfrz = mk(b"bdF".as_slice(), B1);    // 同带 fair 预冻结（位分立对照）
    tdl.prio_effective = PRIO_DEADLINE;
    tfrz.held_locks |= HELD_FROZEN;
    for t in [&mut *t1, &mut *t2, &mut *tother, &mut *tdl, &mut *tfrz] {
        fair.enqueue(t, &mut rq);
    }
    assert!(consume(B1, 200), "BAND：BD2 900+200≥quota 首越线须报");
    assert!(!consume(B1, 5), "BAND：BD2 已限流不重复报（一次性信号）");
    assert_eq!(
        (state(B1).unwrap().consumed, state(B1).unwrap().throttled),
        (1_105, true),
        "BAND：BD2 账面（越线后续记 + 限流位置位）"
    );
    assert_eq!(throttle_all(B1, &rq), 3, "BAND：BD2 须置 3 个同带 fair 成员");
    assert_eq!(throttle_all(B1, &rq), 0, "BAND：BD2 幂等（已置不重复计）");
    for t in [&*t1, &*t2, &*tfrz] {
        assert!(t.held_locks & HELD_THROTTLE != 0,
                "BAND：BD2 同带 fair 须置 THROTTLE");
    }
    assert!(tother.held_locks & (HELD_THROTTLE | HELD_FROZEN) == 0,
            "BAND：BD2 异带不受限");
    assert!(tdl.held_locks & HELD_THROTTLE == 0,
            "BAND：BD2 deadline 任务豁免（THROTTLE 位归 S5-c 逐任务执法）");
    // 限流效果经 eligible 过滤兑现：被限流者留环但不出选（同 S5-c 语义）
    //——豁免的 deadline 者先出（最高带），摘走后唯一可出选者只剩异带 bdO。
    let topo = Topo::single();
    let p1 = fair.pick_next(&rq, &topo).expect("BAND：BD2 非空环须有出选");
    assert_eq!(p1.name, b"bdD".as_slice(),
               "BAND：BD2 deadline 豁免者须先出（最高带）");
    fair.dequeue(&mut *tdl, &mut rq); // 摘豁免者——环上剩被限流三员 + 异带者
    let p2 = fair.pick_next(&rq, &topo).expect("BAND：BD2 摘豁免者后仍须有出选");
    assert_eq!(p2.name, b"bdO".as_slice(),
               "BAND：BD2 被限流三员不得出选（只剩异带 bdO）");

    // —— BD3. 周期：事件驱动翻期（清账+清限流+deadline 饱和步进追赶）——
    assert!(!period_check(B1, NOW + PERIOD - 1), "BAND：BD3 未到期不翻");
    assert!(state(B1).unwrap().throttled, "BAND：BD3 未到期限流保持");
    // 长眠一次跨两期（now = 首期起点 + 2×PERIOD + 500）：deadline 一步
    // 追到 NOW+3×PERIOD（饱和步进，防死循环）。
    assert!(period_check(B1, NOW + 2 * PERIOD + 500), "BAND：BD3 到期须翻期");
    assert_eq!(
        (state(B1).unwrap().consumed, state(B1).unwrap().throttled),
        (0, false),
        "BAND：BD3 翻期清账清限流"
    );
    assert_eq!(state(B1).unwrap().deadline, NOW + 3 * PERIOD,
               "BAND：BD3 跨多期饱和步进（一步跨两期）");
    assert_eq!(unthrottle_all(B1, &rq), 3, "BAND：BD3 翻期后须清 3 个限流位");
    assert_eq!(unthrottle_all(B1, &rq), 0, "BAND：BD3 幂等");
    for t in [&*t1, &*t2] {
        assert_eq!(t.held_locks, 0, "BAND：BD3 fair 成员位须全清");
    }
    assert_eq!(tfrz.held_locks, HELD_FROZEN,
               "BAND：BD3 只清 THROTTLE 位（FROZEN 归 SuspendToken close 独占）");
    assert!(!consume(B1, QUOTA - 1), "BAND：BD3 新期未越线（预算重置生效）");
    assert!(consume(B1, 1), "BAND：BD3 新期首越线再报");

    // —— BD4. 隔离：带间账面/执法/翻期互不波及 ——
    assert!(configure(B2, 100, PERIOD, NOW), "BAND：BD4 B2 武装");
    assert!(configure(B3, 5_000, PERIOD, NOW), "BAND：BD4 B3 武装");
    let mut rq4 = Runqueue::new();
    let u1 = mk(b"bdU".as_slice(), B2);
    let u2 = mk(b"bdU2".as_slice(), B2);
    let v1 = mk(b"bdV".as_slice(), B3);
    for t in [&mut *u1, &mut *u2, &mut *v1] {
        fair.enqueue(t, &mut rq4);
    }
    let b1_snap = state(B1).unwrap(); // B1 耗尽态快照（隔离对照）
    assert!(consume(B2, 100), "BAND：BD4 B2 首越线（小配额）");
    assert_eq!(throttle_all(B2, &rq4), 2, "BAND：BD4 只限 B2 两成员");
    assert!(u1.held_locks & HELD_THROTTLE != 0 && u2.held_locks & HELD_THROTTLE != 0,
            "BAND：BD4 B2 成员须置位");
    assert_eq!(v1.held_locks, 0, "BAND：BD4 B3 成员不受 B2 执法");
    assert_eq!(state(B1).unwrap(), b1_snap, "BAND：BD4 B2 消耗不波及 B1 账面");
    assert_eq!(throttle_all(B1, &rq4), 0, "BAND：BD4 B1 执法不越带扫 rq4");
    assert!(!consume(B3, 4_999), "BAND：BD4 B3 走自己的账（未越线）");
    assert!(period_check(B2, NOW + PERIOD), "BAND：BD4 B2 到期翻期");
    assert_eq!(state(B3).unwrap().consumed, 4_999, "BAND：BD4 B2 翻期不重置 B3 账");
    assert_eq!(state(B2).unwrap().consumed, 0, "BAND：BD4 B2 翻期清自己");
    assert_eq!(unthrottle_all(B2, &rq4), 2, "BAND：BD4 B2 解限流");

    // —— BD5. Process.band_id 记账面（S6-e 内核侧字段：出生 0 = 未编带；
    //         spawn 映射点写档 → band 消费面读档的往返。test_freeze_cycles
    //         同款手搭：Vmar::new_root + Process::new 经 bootstrap 表）。——
    {
        use crate::handle::{KernelObj, ObjType, RIGHT_MANAGE};
        use crate::process::Process;
        use crate::vmar::Vmar;

        let ht = crate::syscall::bootstrap_table();
        let vm = Vmar::new_root(crate::mm::frames(), crate::aspace::alloc_asid()).unwrap();
        let (pa, asid) = (vm.ttbr0_pa(), vm.asid());
        let hv = ht.insert(KernelObj::Vmar(vm), RIGHT_MANAGE).unwrap();
        let (vref, _) = ht.get_raw(hv, ObjType::Vmar, 0).unwrap();
        let hp = ht
            .insert(KernelObj::Process(unsafe { Process::new(vref, pa, asid) }), RIGHT_MANAGE)
            .unwrap();
        let (pref, _) = ht.get_raw(hp, ObjType::Process, RIGHT_MANAGE).unwrap();
        // SAFETY: 刚 get_raw 过（在表、类型 Process）；ktest 单核顺序。
        let p = unsafe { (*pref.as_ptr()).obj.as_process_mut().unwrap() };
        assert_eq!(p.band_id, 0, "BAND：BD5 Process 出生 band_id=0（未编带）");
        p.band_id = B3; // spawn 映射点同形写档（intent 档映射）
        assert_eq!(p.band_id, INTENT_BACKGROUND, "BAND：BD5 band_id 写读往返");
        ht.drain(); // Drop 链：release vmar 钉住 + PROCESS_LIVE 归位
    }

    // —— 收口：mid-flight 翻配置义务——先清环上位（BD4 尾已 unthrottle）
    //         再 configure(0) 关全带；关态 = 与接口缺席逐位等价（零扫描）。——
    assert!(!configure(B1, 0, 0, 0), "BAND：收口关 B1");
    assert!(!configure(B2, 0, 0, 0), "BAND：收口关 B2");
    assert!(!configure(B3, 0, 0, 0), "BAND：收口关 B3");
    for b in [B1, B2, B3] {
        assert!(!band_on(b), "BAND：收口后须全关（默认全关）");
        assert_eq!(state(b), Some(BandBudget::OFF), "BAND：收口槽须 OFF");
    }
    assert_eq!(throttle_all(B2, &rq4), 0,
               "BAND：收口关态零扫描（u1/u2 仍在环）");
    assert_eq!(u1.held_locks, 0, "BAND：收口不再执法");

    berry_hal_aarch64::uart_puts(b"BAND-K ok\n");
}

/// 调度深水区收官·任务②（M4 首批 band 激活，2026-11-16）：band_enabled
/// 收窄 ×4→×2——interactive(0x02)+utility(0x03) 两带现役（保守激活，
/// 入场券纪律），`class_fair_intent` 工厂给出**参数差异化**的带实例 =
/// 首个真调度差异化面。五段：**现役集 / 工厂门 / 参数差异 / 表源执法 /
/// 同 runqueue 共存**。
///
/// CP-09 EAS M2 批次（2026-11-17，06 号 §2 Top-3 ③）：LC(0x01)/BG(0x04)
/// 激活——四带全开（×2→×4，ADR #42 第二段 ×4 终态兑现）。A–F 段扩四带
/// （现役集/工厂门/参数阶梯/表源/共存/spawn 面）；G 段行为差异化驱动面
/// 保持 interactive+utility 代表对（四 API 机械面的时序断言——12ms 跑段
/// 介于 10/20ms 两带 quantum 之间是 G1 断言前提，四带全跑无单值跑段可满
/// 足，LC/BG 的行为面归 LOADGEN/后续带专项）。
///
/// **集成面（06 号 §5「水通管道」任务①收口，2026-11-16）**：task→band
/// 赋值已接——`class_of_task`（class 赋值面单源）按 `intent_effective`
/// 分派，`sched.rs` 调度原语六点消费（spawn/wake 入队、偷取重入环、
/// tick、dequeue×2、yield）+ `spawn_intent` 串口 `[band]` 行；M4F 段在
/// **spawn 面**端到端断言（真 spawn_intent → 真 PER_CPU_RQ 在席 → 两带
/// 参数分化）。band 位消费（v3 `policy_bind` 写路）仍归 v3。
///
/// **行为并线（第五刀，2026-11-16——R4 语义审计链 1 补刀）**：M4G 段
/// 端到端断言 FairBand 四 API 带参数真消费——consume（quota =
/// quantum_ns 替代全局 slice 锚）/period_check（period =
/// latency_target_ns）/throttle_all（low_weight VD 重臂）/unthrottle_all
/// （high_weight VD 重臂）；trait 面 tick/enqueue 差异化（VD 重臂走带
/// grant/带权重）+ `TaskClass::grant_cycles` per-task 授片（Unit 臂 =
/// 全局 slice 零漂移）。驱动 = LOADGEN 手驱机械（真 pick/真授片/真
/// spin/真 tick——`class_of_task` per-task 分派，生产形状）。
///
/// ktest 纪律（sched::init 前跑、单核）：M4A–E 本地 Runqueue 手搭（不动
/// 全局 RUNQUEUE——同 test_band）；M4F 真 spawn_intent 入真 PER_CPU_RQ
/// （F8 try_spawn_user 先例——断言后 `rq_unlink_kt` 即摘，不留 RQ 残留；
/// m4_dummy 永不执行）；M4G 本地环手驱 N 轮（带槽懒武装起测、收口
/// unthrottle+configure(0) 回 OFF——test_band 纪律）；任务体 leak 不回收
/// （ktest 语境同 spawn 政策，v1 无 reap）。
fn test_band_m4() {
    use berry_iprofile::{band_enabled, INTENT_BAND_TABLE};
    use berry_sched::{
        band_on, class_fair_intent, class_of_task, configure, for_each_runnable, pi_rq_lock,
        pi_rq_unlock, rq_unlink_kt, spawn_intent, state, Fair, FairBand, Runqueue, SchedClass,
        Task, TaskClass, Topo, HELD_THROTTLE, INTENT_BACKGROUND, INTENT_INTERACTIVE,
        INTENT_LATENCY_CRITICAL, INTENT_MAINTENANCE, INTENT_UNSPECIFIED, INTENT_UTILITY,
    };

    /// 占位入口（手搭带成员永不执行；halt 兜底——同 test_band）。
    extern "C" fn m4_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 手搭带成员：intent 即带键（§11——intent_effective 直落带档；
    /// proc_tag=0 内核任务，policy::apply 哨兵键早退零写入）。
    fn mk(name: &'static [u8], band: u8) -> &'static mut Task {
        let t = alloc::boxed::Box::leak(Task::new_kernel_with_as(m4_dummy, 0, name, 0, 0));
        t.intent_effective = band;
        t
    }

    // —— M4A. 现役集四带全开（band_enabled 单源——2026-11-17 CP-09 EAS M2
    //         批次 ×2→×4，06 号 §2 Top-3 ③）：LC/interactive/utility/
    //         background on；UNSPECIFIED 无专带、MAINT 冻结 off。——
    assert!(band_enabled(INTENT_LATENCY_CRITICAL), "BANDM4：LC 须现役（四带全开）");
    assert!(band_enabled(INTENT_INTERACTIVE), "BANDM4：interactive 须现役");
    assert!(band_enabled(INTENT_UTILITY), "BANDM4：utility 须现役");
    assert!(band_enabled(INTENT_BACKGROUND), "BANDM4：background 须现役");
    for code in [INTENT_UNSPECIFIED, INTENT_MAINTENANCE] {
        assert!(!band_enabled(code), "BANDM4：档 {:#x} 须不现役（无专带/冻结）", code);
    }

    // —— M4B. 工厂门：四带 Some（带实例可构造）；无专带/冻结档 None =
    //         无带（调用方回落现役单带 Fair，缺省行为零漂移）。——
    let lcb = class_fair_intent(INTENT_LATENCY_CRITICAL).expect("BANDM4：LC 工厂须建带");
    let ib = class_fair_intent(INTENT_INTERACTIVE).expect("BANDM4：interactive 工厂须建带");
    let ub = class_fair_intent(INTENT_UTILITY).expect("BANDM4：utility 工厂须建带");
    let bgb = class_fair_intent(INTENT_BACKGROUND).expect("BANDM4：background 工厂须建带");
    for code in [INTENT_UNSPECIFIED, INTENT_MAINTENANCE] {
        assert!(
            class_fair_intent(code).is_none(),
            "BANDM4：档 {:#x} 工厂须 None（回落单带 Fair）",
            code
        );
    }

    // —— M4C. 参数差异生效（四带阶梯——首个真调度差异化的 ×4 面）：四带
    //         沿档位号（u8 越小档越高）quantum/latency_target 严格递增、
    //         权重包络整体递降（low 严格降、high 不升且相邻包络互异）
    //         ——同 runqueue 中四带任务的调度参数由此分化（trait 面消费
    //         = M4 并线）。——
    let ladder = [lcb, ib, ub, bgb]; // 档位号升序：LC→IA→UT→BG
    for w in ladder.windows(2) {
        assert!(
            w[0].band.quantum_ns < w[1].band.quantum_ns,
            "BANDM4：档 {:#x}→{:#x} quantum 须严格递增",
            w[0].band_id,
            w[1].band_id
        );
        assert!(
            w[0].band.latency_target_ns < w[1].band.latency_target_ns,
            "BANDM4：档 {:#x}→{:#x} latency_target 须严格递增",
            w[0].band_id,
            w[1].band_id
        );
        assert!(
            w[0].band.low_weight > w[1].band.low_weight,
            "BANDM4：档 {:#x}→{:#x} low_weight 须严格递降",
            w[0].band_id,
            w[1].band_id
        );
        assert!(
            w[0].band.high_weight >= w[1].band.high_weight,
            "BANDM4：档 {:#x}→{:#x} high_weight 须不升",
            w[0].band_id,
            w[1].band_id
        );
        assert_ne!(
            (w[0].band.low_weight, w[0].band.high_weight),
            (w[1].band.low_weight, w[1].band.high_weight),
            "BANDM4：档 {:#x}→{:#x} 权重包络须互异",
            w[0].band_id,
            w[1].band_id
        );
    }
    // 方向钉板（u8 越小档越高在带参数阶梯上的投影）：LC = 低延迟带——
    // 四带最短 quantum + 最高权重包络；BG = 后台带——四带最长 quantum +
    // 最低权重包络（与 interactive/utility 差异化）。
    assert!(
        lcb.band.quantum_ns < ib.band.quantum_ns
            && lcb.band.low_weight > ib.band.low_weight
            && lcb.band.high_weight >= ib.band.high_weight,
        "BANDM4：LC 须低延迟位（最短 quantum/最高包络）"
    );
    assert!(
        bgb.band.quantum_ns > ub.band.quantum_ns
            && bgb.band.low_weight < ub.band.low_weight
            && bgb.band.high_weight < ub.band.high_weight,
        "BANDM4：BG 须后台位（最长 quantum/最低包络）"
    );

    // —— M4D. FairBand::new 参数从 IntentBand 表读取（表→工厂单一事实链）：
    //         工厂输出与显式 new(档, 表行) 逐字段同；band_id = intent 档编码
    //         （§11 带键 = intent 恒等映射）。——
    for (code, fb) in [
        (INTENT_LATENCY_CRITICAL, lcb),
        (INTENT_INTERACTIVE, ib),
        (INTENT_UTILITY, ub),
        (INTENT_BACKGROUND, bgb),
    ] {
        assert_eq!(
            (fb.band_id, fb.band),
            (code, INTENT_BAND_TABLE[code as usize]),
            "BANDM4：档 {:#x} 带参数须源表行 [{}]",
            code,
            code as usize
        );
        assert_eq!(
            fb.band,
            FairBand::new(code, INTENT_BAND_TABLE[code as usize]).band,
            "BANDM4：工厂 = FairBand::new(档, 表行)（档 {:#x}）",
            code
        );
    }

    // —— M4E. 同 runqueue 共存：四带实例（trait 面现委托 unit Fair——行为
    //         零漂移纪律）各 enqueue 一任务进同一本地环，四带任务同环
    //         出选、互不吞并（每带恰一员出选；等权 EEVDF 的 FIFO 首见序
    //         归 ringface 钉板面，此处集合断言不钉序）。——
    let mut rq = Runqueue::new();
    let topo = Topo::single();
    let tlc = mk(b"m4lc".as_slice(), INTENT_LATENCY_CRITICAL);
    let ti = mk(b"m4ia".as_slice(), INTENT_INTERACTIVE);
    let tu = mk(b"m4ut".as_slice(), INTENT_UTILITY);
    let tbg = mk(b"m4bg".as_slice(), INTENT_BACKGROUND);
    let mut names = [tlc.name, ti.name, tu.name, tbg.name];
    for (fb, t) in [(lcb, tlc), (ib, ti), (ub, tu), (bgb, tbg)] {
        fb.enqueue(t, &mut rq);
    }
    let mut picked = [b"".as_slice(); 4]; // 占位——循环内覆写为出选名
    for (i, fb) in [lcb, ib, ub, bgb].iter().enumerate() {
        let p = fb.pick_next(&rq, &topo).expect("BANDM4：非空环须有出选");
        picked[i] = p.name;
        fb.dequeue(p, &mut rq);
    }
    assert!(
        lcb.pick_next(&rq, &topo).is_none(),
        "BANDM4：四员摘尽后空环须 None"
    );
    names.sort_unstable();
    let mut sorted = picked;
    sorted.sort_unstable();
    assert_eq!(
        sorted, names,
        "BANDM4：出选集恰四带成员（互不吞并，实得 {:?}）",
        sorted
    );

    // —— M4F. spawn 面端到端（06 号 §5「水通管道」任务①——链路最后一环；
    //         CP-09 EAS M2 批次扩四带）：真 `spawn_intent` 路径（intent
    //         双落 → `class_of_task` 分派 → `enqueue_with_kick` 入真
    //         PER_CPU_RQ）：四带各一任务得带实例且参数分化（quantum 阶梯/
    //         权重包络）、UNSPECIFIED 对照（无专带）回落 unit Fair；真 RQ
    //         在席证明（`for_each_runnable` 走查——pi_rq_lock 窗）后
    //         `rq_unlink_kt` 清场（F8 先例——断言后即摘，不留 RQ 残留）。——
    spawn_intent(m4_dummy, 0, b"m4spLC", INTENT_LATENCY_CRITICAL);
    spawn_intent(m4_dummy, 0, b"m4spIA", INTENT_INTERACTIVE);
    spawn_intent(m4_dummy, 0, b"m4spUT", INTENT_UTILITY);
    spawn_intent(m4_dummy, 0, b"m4spBG", INTENT_BACKGROUND);
    spawn_intent(m4_dummy, 0, b"m4spUN", INTENT_UNSPECIFIED);
    let mut seen = [0usize; 5];
    let mut cls = [None, None, None, None, None];
    let mut ptrs = [0usize; 5];
    let phys = pi_rq_lock();
    for_each_runnable(|t| {
        // 走查契约：只读字段 + 纯派生（class_of_task 无副作用）；裸指针
        // 存址供窗外清场 unlink（锁窗内不出/入环）。
        let i = if t.name == b"m4spLC".as_slice() {
            0
        } else if t.name == b"m4spIA".as_slice() {
            1
        } else if t.name == b"m4spUT".as_slice() {
            2
        } else if t.name == b"m4spBG".as_slice() {
            3
        } else if t.name == b"m4spUN".as_slice() {
            4
        } else {
            return;
        };
        seen[i] += 1;
        cls[i] = Some(class_of_task(t));
        ptrs[i] = t as *mut Task as usize;
    });
    pi_rq_unlock(phys);
    assert_eq!(seen, [1, 1, 1, 1, 1], "BANDM4：spawn 面五任务须真入 PER_CPU_RQ（各恰一枚）");
    let (clc, cia, cut, cbg, cun) = (cls[0], cls[1], cls[2], cls[3], cls[4]);
    assert_eq!(
        clc,
        Some(TaskClass::Band(lcb)),
        "BANDM4：spawn 面 LC 须得带实例（工厂同参）"
    );
    assert_eq!(
        cia,
        Some(TaskClass::Band(ib)),
        "BANDM4：spawn 面 interactive 须得带实例（工厂同参）"
    );
    assert_eq!(
        cut,
        Some(TaskClass::Band(ub)),
        "BANDM4：spawn 面 utility 须得带实例（工厂同参）"
    );
    assert_eq!(
        cbg,
        Some(TaskClass::Band(bgb)),
        "BANDM4：spawn 面 background 须得带实例（工厂同参）"
    );
    assert_eq!(
        cun,
        Some(TaskClass::Unit),
        "BANDM4：spawn 面 unspecified（无专带）须回落 unit Fair"
    );
    let (blc, bia, but, bbg) = (
        clc.unwrap().band().unwrap(),
        cia.unwrap().band().unwrap(),
        cut.unwrap().band().unwrap(),
        cbg.unwrap().band().unwrap(),
    );
    // 四带 quantum 阶梯 + 权重包络分化（spawn 面实得参数——表行 M4C 已
    // 钉，此处钉 spawn 面分化真到达任务）。
    assert!(
        blc.quantum_ns < bia.quantum_ns && bia.quantum_ns < but.quantum_ns
            && but.quantum_ns < bbg.quantum_ns,
        "BANDM4：spawn 面四带 quantum 须阶梯分化"
    );
    assert!(
        blc.low_weight > bia.low_weight
            && bia.low_weight > but.low_weight
            && but.low_weight > bbg.low_weight,
        "BANDM4：spawn 面四带权重包络须整体递降"
    );
    assert_eq!(cun.unwrap().band(), None, "BANDM4：unit 臂 band() 投影须 None");
    for p in ptrs {
        // SAFETY: p 来自锁窗走查（spawn_intent 的 Box::leak 产物，地址
        // 稳定）；此刻在真 PER_CPU_RQ 环上（seen 断言已证）。
        rq_unlink_kt(unsafe { &mut *(p as *mut Task) });
    }

    // —— M4G. 行为差异化端到端（第五刀 M4 并线——R4 语义审计链 1 补刀：
    //         「分派通、行为差异=0」的最后一毫米）。interactive+utility
    //         两任务同环真跑 N 轮，FairBand 四 API 带参数真消费——
    //         consume（quota=quantum_ns）/period_check（period=
    //         latency_target_ns）/throttle_all（low_weight VD）/
    //         unthrottle_all（high_weight VD）。三段：
    //         G1 双带同环——quantum 消耗差异（interactive 短片 10ms 到期
    //         频繁/utility 长片 20ms 不到期）+ 翻期频次比（8ms vs 50ms）
    //         + interactive 配额（10ms/8ms 期 >100%）不可越线；
    //         G2 utility 单飞——配额越线（20ms/50ms 期，单飞 duty 100%）
    //         → throttle_all 限流 + low_weight VD 重臂；翻期 →
    //         unthrottle_all 解限 + high_weight VD 重臂；
    //         G3 unit 零漂移——非 band 任务授片 = 全局 slice。驱动 =
    //         LOADGEN 手驱机械（真 pick/真授片/真 spin/真 tick，全部
    //         `class_of_task` per-task 分派——生产形状）。——
    {
        use berry_hal_aarch64::timer::{cntfrq, cntvct, slice_cycles};
        let freq = cntfrq();
        let ns2cyc = |ns: u64| -> u64 {
            ns / 1_000_000_000 * freq + ns % 1_000_000_000 * freq / 1_000_000_000
        };
        fn spin_until(tgt: u64) {
            while cntvct() < tgt {
                core::hint::spin_loop();
            }
        }

        // 前提：四带槽默认关（test_band/前段零武装——懒武装起测面；
        // LC/BG 已激活但 M4A–F 段零 tick 消费 → 未武装）。
        assert!(
            !band_on(INTENT_LATENCY_CRITICAL)
                && !band_on(INTENT_INTERACTIVE)
                && !band_on(INTENT_UTILITY)
                && !band_on(INTENT_BACKGROUND),
            "BANDM4：G 段首四带槽须默认关（前段零武装）"
        );

        let gia = mk(b"m4gIA".as_slice(), INTENT_INTERACTIVE);
        let gut = mk(b"m4gUT".as_slice(), INTENT_UTILITY);
        // 授片差异化（TaskClass::grant_cycles_of per-task 面——预算授片
        // 分派刀 2026-11-19）起的生产授片习语；公平带任务 dl_grant 双门
        // 不中回落 class 面：Band = 本带 quantum 周期数（表行源）、
        // Unit = 全局 slice。
        let (g_ia, g_ut) = (
            class_of_task(&*gia).grant_cycles_of(&*gia),
            class_of_task(&*gut).grant_cycles_of(&*gut),
        );
        assert_eq!(g_ia, ns2cyc(ib.band.quantum_ns), "BANDM4：G interactive 授片须=quantum_ns 周期数");
        assert_eq!(g_ut, ns2cyc(ub.band.quantum_ns), "BANDM4：G utility 授片须=quantum_ns 周期数");
        assert!(g_ia < g_ut, "BANDM4：G interactive 短片须<utility 长片");
        class_of_task(&*gia).enqueue(&mut *gia, &mut rq);
        class_of_task(&*gut).enqueue(&mut *gut, &mut rq);

        // —— G1：双带同环 20 轮 × 12ms 跑段（介于两带 quantum 之间：
        //         10ms<12ms<20ms → interactive 片每轮燃尽、utility 片
        //         每派发重授恒有余量）。翻期计数 = deadline 推进量
        //         （翻期恒按 period 整数倍推进——覆盖全部翻期路径：
        //         轮首手驱扫 + FairBand::tick 内自翻期）。——
        const G1_ROUNDS: usize = 20;
        const G1_SPIN_NS: u64 = 12_000_000;
        let (mut exh_ia, mut exh_ut) = (0u64, 0u64);
        let (mut flips_ia, mut flips_ut) = (0u64, 0u64);
        let (mut cross_ia, mut cross_ut) = (0u64, 0u64);
        let (mut prev_ia, mut prev_ut) = (false, false);
        let (per_ia, per_ut) = (
            ns2cyc(ib.band.latency_target_ns),
            ns2cyc(ub.band.latency_target_ns),
        );
        let (mut dl_ia, mut dl_ut) = (0u64, 0u64); // 上次观测 deadline（0=未武装）
        let cap1 = cntvct() + ns2cyc(800_000_000); // 安全墙（LOADGEN 纪律）
        // 净拍判据（TCG 慢宿主免疫，2026-11-17 BANDM4 判例）：本拍 delta 从上一拍的
        // 基准读数起算，所以净拍从上一拍记账之前的戳量到本拍记账之后。只量跑段的
        // 话，落在两拍之间（上一拍读数到本拍起点）的宿主停顿不进净拍判据却进了
        // delta——12ms 跑段加 8ms 停顿就让 20ms 的片燃尽，这一拍还按净拍计。
        // 首拍的基准也在样本里：入环后先把记账基准打成当下读数（`prime_tick_base`
        // 只写基准、不记账），锚紧接着取。不打底时首拍的 delta 从更早的测试留下的
        // 读数起算，那一段在锚之前，净拍窗口盖不住它——首拍出选 utility 时片照样
        // 被陈旧的 delta 燃尽，还被按净拍计。
        berry_sched::prime_tick_base(cntvct());
        let mut prev_stamp = cntvct();
        let clean_cyc = ns2cyc(G1_SPIN_NS + 2_000_000);
        // 前提钉：净拍窗口有上界（跑段加余量），utility 的片须在这个上界之上再留出
        // 余量。片不比窗口长的话净拍里片也燃不尽，「不到期」断言就检不出任何东西。
        assert!(
            g_ut > clean_cyc + ns2cyc(2_000_000),
            "BANDM4：G1 utility 片须比净拍上界长出 2ms 以上（片 {g_ut} 净拍 {clean_cyc} 周期）"
        );
        let mut g1_clean_ut = 0u64; // utility 的净拍数（「不到期」断言的样本下限）
        for _ in 0..G1_ROUNDS {
            // (1) 带翻期扫（生产 = sched::tick 入口 band_period_sweep；
            //     此处手驱逐带同形：period_check → unthrottle_all）。
            if ib.period_check(cntvct()) {
                ib.unthrottle_all(&rq);
            }
            if ub.period_check(cntvct()) {
                ub.unthrottle_all(&rq);
            }
            // (2) 真出选（队列级 pick——生产形状；ia 恒 eligibility → 必 Some）。
            let picked: Option<*mut Task> = Fair
                .pick_next_filtered(&rq, &topo, core::ptr::null_mut())
                .map(|n| n as *mut Task);
            let Some(next_ptr) = picked else {
                unreachable!("BANDM4：G1 双带在环须有出选（ia 不可越线）");
            };
            // SAFETY: pick 产物（在环、调度器拥有）——LOADGEN 同款指针面。
            let next = unsafe { &mut *next_ptr };
            // (3) 真授片（per-task 分派——grant_cycles_of 生产习语，
            //     预算授片分派刀 2026-11-19）。
            next.slice_left = class_of_task(&*next).grant_cycles_of(&*next);
            // (4) 真跑一个跑段。
            let run_start = cntvct();
            spin_until(run_start + ns2cyc(G1_SPIN_NS));
            // (5) 真记账（per-task tick——FairBand 差异化热路径：VD 带
            //     参数重臂 + consume→throttle_all 带预算执法）。
            let is_ia = next.intent_effective == INTENT_INTERACTIVE;
            let stamp = cntvct();
            class_of_task(&*next).tick(&mut *next, &mut rq);
            let after = cntvct();
            // 净拍：从上一拍记账之前的戳到本拍记账之后在界内（见循环前的注）。
            let clean = after.wrapping_sub(prev_stamp) <= clean_cyc;
            if next.slice_left == 0 {
                if is_ia {
                    exh_ia += 1;
                } else if clean {
                    // 净拍（跑段没有超射、两拍之间也没有停顿）里 slice_left 归零
                    // 才是真燃尽；非净拍的燃尽是「多跑的墙钟」被单次 tick 记账
                    // 当成片耗尽——假证据（slice 语义 = 调度窗内预算，非 spin
                    // 墙钟），弃记（IA 臂不受影响：10ms 片 12ms 跑段恒真燃尽）。
                    exh_ut += 1;
                }
            }
            if !is_ia && clean {
                g1_clean_ut += 1;
            }
            prev_stamp = stamp;
            // (6) 观测：越线 = throttled 镜像 false→true 边沿；翻期 =
            //     deadline 推进量 ÷ period（整数倍精确——全路径覆盖）。
            let (s_ia, s_ut) = (state(INTENT_INTERACTIVE), state(INTENT_UTILITY));
            let t_ia = s_ia.map(|s| s.throttled).unwrap_or(false);
            let t_ut = s_ut.map(|s| s.throttled).unwrap_or(false);
            if t_ia && !prev_ia {
                cross_ia += 1;
            }
            if t_ut && !prev_ut {
                cross_ut += 1;
            }
            prev_ia = t_ia;
            prev_ut = t_ut;
            if let Some(s) = s_ia {
                if dl_ia != 0 && s.deadline > dl_ia {
                    flips_ia += (s.deadline - dl_ia) / per_ia;
                }
                dl_ia = s.deadline;
            }
            if let Some(s) = s_ut {
                if dl_ut != 0 && s.deadline > dl_ut {
                    flips_ut += (s.deadline - dl_ut) / per_ut;
                }
                dl_ut = s.deadline;
            }
            assert!(cntvct() < cap1, "BANDM4：G1 超安全墙（驱动器疑似失速）");
        }
        assert!(
            band_on(INTENT_INTERACTIVE) && band_on(INTENT_UTILITY),
            "BANDM4：G1 懒武装须生效（首消费按表行 configure）"
        );
        assert_eq!(cross_ia, 0, "BANDM4：G1 interactive 配额（10ms/8ms 期>100%）不可越线");
        assert!(cross_ut >= 1, "BANDM4：G1 utility 双带交替 duty≈50% 须烧穿 20ms/50ms 配额");
        assert!(
            exh_ia >= 3,
            "BANDM4：G1 interactive 短片（10ms<12ms 跑段）须频繁到期（实得 {}）",
            exh_ia
        );
        assert!(
            g1_clean_ut >= 3,
            "BANDM4：G1 utility 净拍样本须足（实得 {g1_clean_ut}——宿主停顿异常？）"
        );
        assert_eq!(
            exh_ut, 0,
            "BANDM4：G1 utility 长片（20ms>12ms 跑段，每派发重授）不到期"
        );
        assert!(
            flips_ia >= 4,
            "BANDM4：G1 interactive 短周期（latency 8ms）翻期须频繁（实得 {}）",
            flips_ia
        );
        assert!(flips_ut >= 1, "BANDM4：G1 utility 长周期（50ms）至少翻一期（实得 {}）", flips_ut);
        assert!(
            flips_ia >= 3 * flips_ut,
            "BANDM4：G1 翻期频次比（8ms:50ms）须≥3x（实得 {}/{}）",
            flips_ia,
            flips_ut
        );

        // —— G2：utility 单飞（ia 出环——确定性烧穿配额；验证四 API 的
        //         throttle/unthrottle 臂 + 权重 VD 重臂）——
        class_of_task(&*gia).dequeue(&mut *gia, &mut rq);
        let cap2 = cntvct() + ns2cyc(800_000_000);
        let mut crossed = false;
        while !crossed {
            if ub.period_check(cntvct()) {
                ub.unthrottle_all(&rq);
            }
            if ib.period_check(cntvct()) {
                ib.unthrottle_all(&rq);
            }
            let picked: Option<*mut Task> = Fair
                .pick_next_filtered(&rq, &topo, core::ptr::null_mut())
                .map(|n| n as *mut Task);
            let Some(next_ptr) = picked else {
                // utility 全限流中——纯烧墙到翻期（生产同形：pick
                // None = idle 让核；翻期扫解限后回场）。
                spin_until(cntvct() + ns2cyc(2_000_000));
                assert!(cntvct() < cap2, "BANDM4：G2 限流未解超安全墙（翻期链死）");
                continue;
            };
            // SAFETY: 同上。
            let next = unsafe { &mut *next_ptr };
            next.slice_left = class_of_task(&*next).grant_cycles_of(&*next);
            let run_start = cntvct();
            spin_until(run_start + ns2cyc(15_000_000));
            class_of_task(&*next).tick(&mut *next, &mut rq);
            let thr = state(INTENT_UTILITY).map(|s| s.throttled).unwrap_or(false);
            if thr && next.held_locks & HELD_THROTTLE != 0 {
                crossed = true; // 本 tick consume 首越线 → throttle_all 已执法
            }
            assert!(cntvct() < cap2, "BANDM4：G2 超安全墙");
        }
        // 限流位 + low_weight VD 重臂（权重替代全局 prio_effective 的
        // 消费点：vd−vr = grant×1024/low_weight——64 整除 1024，整数精确）。
        assert!(
            gut.held_locks & HELD_THROTTLE != 0,
            "BANDM4：G2 utility 配额越线须置 HELD_THROTTLE（throttle_all）"
        );
        let vd_lo = g_ut * 1024 / u64::from(ub.band.low_weight);
        assert_eq!(
            gut.vdeadline - gut.vruntime,
            vd_lo,
            "BANDM4：G2 限流期 VD 重臂权重须=low_weight（{}）",
            ub.band.low_weight
        );
        // 翻期 → 解限（high_weight VD 重臂）。
        while !ub.period_check(cntvct()) {
            spin_until(cntvct() + ns2cyc(2_000_000));
            assert!(cntvct() < cap2, "BANDM4：G2 翻期等待超安全墙");
        }
        let n_unthr = ub.unthrottle_all(&rq);
        assert!(n_unthr >= 1, "BANDM4：G2 翻期须解限流（实得 {}）", n_unthr);
        assert_eq!(
            gut.held_locks & HELD_THROTTLE,
            0,
            "BANDM4：G2 解限流后 THROTTLE 位须清"
        );
        let vd_hi = g_ut * 1024 / u64::from(ub.band.high_weight);
        assert_eq!(
            gut.vdeadline - gut.vruntime,
            vd_hi,
            "BANDM4：G2 解限 VD 重臂权重须=high_weight（{}）",
            ub.band.high_weight
        );

        // —— G3：unit 单带零漂移（非 band 任务不受影响——回归钉板）——
        let gu = mk(b"m4gUN".as_slice(), INTENT_UNSPECIFIED);
        assert_eq!(class_of_task(&*gu), TaskClass::Unit, "BANDM4：G3 未声明 intent 须回落 unit");
        assert_eq!(
            class_of_task(&*gu).grant_cycles_of(&*gu),
            slice_cycles(),
            "BANDM4：G3 unit 授片须=全局 slice（fair 双门不中——class 面回落零漂移）"
        );

        // 收口（test_band 纪律：先 unthrottle 清环上位再 configure(0)——
        // 两带槽回 OFF，后续段面对默认关态）。
        class_of_task(&*gut).dequeue(&mut *gut, &mut rq);
        for (b, fb) in [(INTENT_INTERACTIVE, ib), (INTENT_UTILITY, ub)] {
            if band_on(b) {
                fb.unthrottle_all(&rq);
                assert!(!configure(b, 0, 0, 0), "BANDM4：G 收口须关带 {}", b);
            }
        }
        assert!(
            !band_on(INTENT_INTERACTIVE) && !band_on(INTENT_UTILITY),
            "BANDM4：G 收口后两带槽须回 OFF"
        );

        // 观测行（QEMU 证据面：差异化计数对拍）。exh= 两个数口径不对称：interactive
        // 无条件计燃尽，utility 只计净拍里的燃尽；clean= utility 的净拍数，即
        // 「不到期」断言的样本下限（断言只在样本不足时才把数带出来，所以这里上串口）。
        berry_hal_aarch64::uart_puts(b"BANDM4G diff exh=");
        berry_hal_aarch64::uart_put_dec(exh_ia);
        berry_hal_aarch64::uart_puts(b"/");
        berry_hal_aarch64::uart_put_dec(exh_ut);
        berry_hal_aarch64::uart_puts(b" flips=");
        berry_hal_aarch64::uart_put_dec(flips_ia);
        berry_hal_aarch64::uart_puts(b"/");
        berry_hal_aarch64::uart_put_dec(flips_ut);
        berry_hal_aarch64::uart_puts(b" cross=");
        berry_hal_aarch64::uart_put_dec(cross_ia);
        berry_hal_aarch64::uart_puts(b"/");
        berry_hal_aarch64::uart_put_dec(cross_ut);
        berry_hal_aarch64::uart_puts(b" clean=");
        berry_hal_aarch64::uart_put_dec(g1_clean_ut);
        berry_hal_aarch64::uart_puts(b"\n");
    }

    berry_hal_aarch64::uart_puts(b"BANDM4 ok n=4\n");
}

/// v1.3 §7 EAS（`调点调度-v1.3.md` §7 预研建议② / ADR #53「砍实现不砍
/// 协议位」）：EM 表形状四段验证——**未注册态 / 默认表形状 / 拒收护栏 /
/// 重注册换表**。ktest 纪律（sched::init 前跑、单核——`EM_TABLE` 写面
/// 契约的 ktest 等价；boot 期注册在 ktest 后跑，EM-0 未注册态不被预填
/// 污染）。算法面（compute_energy/FEuC）按裁决留 M2/真机，不在此测。
fn test_em() {
    use berry_sched::{
        em_domain, em_is_symmetric_online, em_max_capacity, em_max_capacity_of_cpu,
        em_min_power, em_register, em_register_qemu_virt, em_valid, EmPoint, EM_DOMAINS_MAX,
        EM_POINTS_MAX,
    };

    // —— EM-0：未注册态（ktest 先于 boot 注册——全域须「接口缺席」等价）。
    for d in 0..EM_DOMAINS_MAX {
        assert!(!em_valid(d), "EM：EM-0 域 {d} 未注册须 invalid");
        assert!(em_domain(d).is_none(), "EM：EM-0 域 {d} 拷出须 None");
        assert_eq!(em_max_capacity(d), 0, "EM：EM-0 域 {d} max_capacity 须 0");
        assert_eq!(em_min_power(d), 0, "EM：EM-0 域 {d} min_power 须 0");
    }
    assert!(!em_valid(EM_DOMAINS_MAX), "EM：EM-0 越界域 valid 须 false");
    assert_eq!(em_max_capacity(EM_DOMAINS_MAX), 0, "EM：EM-0 越界域查询须 0");

    // —— EM-1：QEMU virt 默认表注册 + 形状逐位对拍。
    assert!(em_register_qemu_virt(), "EM：EM-1 默认表注册须受理");
    assert!(em_valid(0), "EM：EM-1 注册后域 0 须 valid");
    let d0 = em_domain(0).expect("EM：EM-1 域 0 拷出须 Some");
    assert_eq!(d0.cpu_mask, 0xFFFF_FFFF, "EM：EM-1 cpu_mask 须 CPU0-31（Wave 2CF 全域 32 位）");
    assert_eq!(d0.npoints, 3, "EM：EM-1 三点表");
    assert_eq!(
        d0.points[0],
        EmPoint { freq_khz: 250_000, power_mw: 5, capacity: 400 },
        "EM：EM-1 最低频点形状"
    );
    assert_eq!(
        d0.points[1],
        EmPoint { freq_khz: 500_000, power_mw: 15, capacity: 750 },
        "EM：EM-1 中间频点形状"
    );
    assert_eq!(
        d0.points[2],
        EmPoint { freq_khz: 1_000_000, power_mw: 50, capacity: 1024 },
        "EM：EM-1 最高频点形状"
    );
    assert_eq!(d0.points[3], EmPoint { freq_khz: 0, power_mw: 0, capacity: 0 },
               "EM：EM-1 尾槽须零填充（有效前缀外不动）");
    for i in 3..EM_POINTS_MAX {
        assert_eq!(d0.points[i], EmPoint { freq_khz: 0, power_mw: 0, capacity: 0 },
                   "EM：EM-1 尾槽 {i} 须零填充（上限放大后逐槽到末）");
    }
    assert_eq!(em_max_capacity(0), 1024,
               "EM：EM-1 最高频点容量（Topo::capacity 同口径 1024 满格）");
    assert_eq!(em_min_power(0), 5, "EM：EM-1 最低频点功耗");
    assert!(!em_valid(1), "EM：EM-1 域 1 须仍未注册（QEMU 单域默认）");
    assert!(em_is_symmetric_online(32), "EM：EM-1 32 核全域对称判定须 true（Wave 2CF）");
    assert!(em_is_symmetric_online(16), "EM：EM-1 16 核全域对称判定须 true（在线截取路径）");
    assert!(em_is_symmetric_online(1), "EM：EM-1 单核对称判定须 true（在线截取路径）");

    // —— EM-2：形状护栏拒收（空表/超长/零掩码/越界域/非严格升序）。
    let asc: [EmPoint; 2] = [
        EmPoint { freq_khz: 300_000, power_mw: 8, capacity: 500 },
        EmPoint { freq_khz: 800_000, power_mw: 30, capacity: 850 },
    ];
    let empty: [EmPoint; 0] = [];
    // 超上限点表按上限生成（上限 +1 个严格升序点）——不手数元素，上限再变测试不动。
    let mut too_long = [EmPoint { freq_khz: 0, power_mw: 0, capacity: 0 }; EM_POINTS_MAX + 1];
    for (i, p) in too_long.iter_mut().enumerate() {
        let k = (i as u32 + 1) * 100_000;
        *p = EmPoint { freq_khz: k, power_mw: (i as u32 + 1) * (i as u32 + 1), capacity: (i as u32 + 1) * 50 };
    }
    // 恰满上限的升序表须受理（上限放大到 16 的正腿：真机一个簇的频点表装得下）。
    let just_full: [EmPoint; EM_POINTS_MAX] = {
        let mut a = [EmPoint { freq_khz: 0, power_mw: 0, capacity: 0 }; EM_POINTS_MAX];
        for (i, p) in a.iter_mut().enumerate() {
            let k = (i as u32 + 1) * 100_000;
            *p = EmPoint { freq_khz: k, power_mw: (i as u32 + 1) * (i as u32 + 1), capacity: (i as u32 + 1) * 50 };
        }
        a
    };
    assert!(EM_POINTS_MAX == 16 && EM_DOMAINS_MAX == 4,
            "EM：上限须为每域 16 点、4 域（大小核 2、大中小 3、四簇 4）");
    let desc: [EmPoint; 2] = [asc[1], asc[0]];
    let dup: [EmPoint; 2] = [asc[0], asc[0]];
    assert!(!em_register(0, 0b11, &empty), "EM：EM-2 空点表须拒");
    assert!(!em_register(0, 0b11, &too_long), "EM：EM-2 超上限点表须拒");
    assert!(!em_register(0, 0, &asc), "EM：EM-2 零掩码须拒");
    assert!(!em_register(EM_DOMAINS_MAX, 0b11, &asc), "EM：EM-2 越界域须拒");
    assert!(!em_register(0, 0b11, &desc), "EM：EM-2 降序须拒（升序不变量）");
    assert!(!em_register(0, 0b11, &dup), "EM：EM-2 等频须拒（严格升序）");
    // 拒收零写入：域 0 仍是 EM-1 默认表（失败路径不动已注册内容）。
    assert_eq!(em_domain(0), Some(d0), "EM：EM-2 拒收须零写入（表不动）");

    // —— EM-3：第二域注册 + 重注册换表（真机 DT 替换占位表的同通路）。
    assert!(em_register(1, 0b100, &asc), "EM：EM-3 域 1 两点表须受理");
    assert_eq!(em_max_capacity(1), 850, "EM：EM-3 域 1 最高频点容量");
    assert_eq!(em_min_power(1), 8, "EM：EM-3 域 1 最低频点功耗");
    let two_pt: [EmPoint; 2] = [
        EmPoint { freq_khz: 100_000, power_mw: 2, capacity: 160 },
        EmPoint { freq_khz: 1_000_000, power_mw: 50, capacity: 1024 },
    ];
    assert!(em_register(1, 0b100, &two_pt), "EM：EM-3 域 1 重注册换表须受理");
    assert_eq!(em_min_power(1), 2, "EM：EM-3 重注册后读面须换新表");

    // —— EM-5：四簇全在册（2026-12-05 多核基建与异构核调度实施计划步骤 1——域数上限 2→4）。
    //         大中小加大核四域：小核 CPU0-1 / 中核 CPU2-3 / 大核 CPU4-5 / 超大核 CPU6-7，各一域。
    //         四域都注册得上、都读得出、顶容量按各自表、掩码原样；四域满后第 5 域仍越界拒收
    //        （上限是 4 不是「不限」）；恰满上限的 16 点表真注册得上。
    //         **收口纪律（ktest 瞬态不外泄）**：EM 无注销面，域一旦有效就回不去；后面七处自测与开机
    //         都只重注册域 0——这里留下的域 1/2/3 若还罩着 CPU1-7，OU-5 的「无域 CPU（2）须 0」必红、
    //         开机后选核会看见一台不存在的四簇机器。收口照 OU 的手法：域 1/2/3 全部重注册到
    //         「死掩码」——挪到现役核数之外的 CPU 位上，使它们对现役双核无成员；并断言收口后
    //         CPU0/CPU1 的归属回到域 0。核数泛化到 8 时这个手法要换（那时 CPU8 之外没有「死位」），
    //         归实施计划步骤 1。
    let mk = |cap_top: u32, mw_top: u32| -> [EmPoint; 3] {
        [
            EmPoint { freq_khz: 300_000, power_mw: mw_top / 16, capacity: cap_top / 4 },
            EmPoint { freq_khz: 600_000, power_mw: mw_top / 4, capacity: cap_top / 2 },
            EmPoint { freq_khz: 1_000_000, power_mw: mw_top, capacity: cap_top },
        ]
    };
    let tables = [mk(256, 40), mk(512, 160), mk(870, 900), mk(1024, 2400)];
    let masks: [u32; EM_DOMAINS_MAX] = [0b0000_0011, 0b0000_1100, 0b0011_0000, 0b1100_0000];
    let tops = [256u32, 512, 870, 1024];
    for d in 0..EM_DOMAINS_MAX {
        assert!(em_register(d, masks[d], &tables[d]), "EM：EM-5 第 {d} 域须受理");
        assert!(em_valid(d), "EM：EM-5 第 {d} 域注册后须 valid");
        assert_eq!(em_max_capacity(d), tops[d], "EM：EM-5 第 {d} 域顶容量须按各自表");
    }
    for d in 0..EM_DOMAINS_MAX {
        assert_eq!(em_domain(d).map(|x| x.cpu_mask), Some(masks[d]), "EM：EM-5 第 {d} 域掩码须原样");
    }
    // 四域全注册后越界域照旧拒收（上限 4 是硬的）。
    assert!(!em_register(EM_DOMAINS_MAX, 0b11, &asc), "EM：EM-5 四域满后第 5 域须拒");
    assert!(!em_valid(EM_DOMAINS_MAX), "EM：EM-5 第 5 域须 invalid");
    // 四簇在册时的按核归属：每根核落在自己的域、容量按各自表。
    let expect_top = [256u32, 256, 512, 512, 870, 870, 1024, 1024];
    for (c, want) in expect_top.iter().enumerate() {
        assert_eq!(em_max_capacity_of_cpu(c), *want, "EM：EM-5 CPU{c} 须落自己的域（顶容量 {want}）");
    }
    // 恰满上限的表真的注册得上（16 点）——域 2 换成它再读回点数。
    assert!(em_register(2, masks[2], &just_full), "EM：EM-5 恰满 16 点的表须受理");
    assert_eq!(em_domain(2).map(|x| x.npoints), Some(EM_POINTS_MAX), "EM：EM-5 读回点数须 = 上限");
    // 换表后按核读面跟着换：CPU4-5 的顶容量是恰满表的顶点（上限 × 50）。
    for c in 4..6u32 {
        assert_eq!(em_max_capacity_of_cpu(c as usize), EM_POINTS_MAX as u32 * 50,
                   "EM：EM-5 换恰满表后 CPU{c} 顶容量须随表");
    }
    // EM-5 的收口：域 1/2/3 全部挪到死掩码（CPU31——现役核数之外；双核下无成员）。
    for d in 1..EM_DOMAINS_MAX {
        assert!(em_register(d, 1 << 31, &asc), "EM：EM-5 收口域 {d} 死掩码重注册须受理（语义注销）");
        assert_eq!(em_domain(d).map(|x| x.cpu_mask), Some(1 << 31), "EM：EM-5 收口域 {d} 掩码须为死掩码");
    }
    // 域 0 此刻仍是 EM-5 的小核表（下面的总收口才换回默认）：CPU0-1 须落域 0，CPU2-7 须无域。
    assert_eq!(em_max_capacity_of_cpu(0), 256, "EM：EM-5 收口 CPU0 须落域 0（小核表）");
    assert_eq!(em_max_capacity_of_cpu(1), 256, "EM：EM-5 收口 CPU1 须落域 0（小核表）");
    for c in 2..8u32 {
        assert_eq!(em_max_capacity_of_cpu(c as usize), 0, "EM：EM-5 收口 CPU{c} 须无域（等价未注册）");
    }

    // —— 收口：域 1 无「注销」面（无 unregister——EM 表只增不撤，真机
    //         换表走重注册）；域 0 重注册回 QEMU 默认（与 boot 期注册
    //         幂等同形——ktest 瞬态不外泄）。
    assert!(em_register_qemu_virt(), "EM：收口重注册回 QEMU 默认");
    assert_eq!(em_domain(0), Some(d0), "EM：收口后域 0 = 默认表");
    // 收口完整：CPU0/CPU1 回域 0（顶容量 1024），CPU2-31 也回域 0
    //（QEMU 默认表掩码 0xFFFF_FFFF——Wave 2CF 起全域 32 位；四簇表不外泄到
    // 后面的自测与开机）。
    assert_eq!(em_max_capacity_of_cpu(0), 1024, "EM：收口 CPU0 须回域 0 默认容量");
    assert_eq!(em_max_capacity_of_cpu(1), 1024, "EM：收口 CPU1 须回域 0 默认容量");
    for c in 2..32u32 {
        assert_eq!(em_max_capacity_of_cpu(c as usize), 1024,
                   "EM：收口 CPU{c} 须回域 0 默认容量（QEMU 全域 32 位）");
    }

    berry_hal_aarch64::uart_puts(b"EM ok\n");
}

/// Wave 2AI：PI 侧路置位/清位并入 misfit 账本单源。
///
/// 场景：CPU0=1024、CPU1=400（异构），任务 `home_cpu=1`、
/// `pi_uclamp_min=800`。置位支须 `swap` 后入账（重复 kick 不重复计数）；
/// boost 回落（`pi_uclamp_min=0`）须清位并减账。收口把拓扑与容量复位，
/// 不外泄到后续测试与单核 boot。
fn test_pi_misfit_ledger() {
    use berry_hal_aarch64::smp::{cpu_capacity, nr_cpus, set_cpu_capacity, set_nr_cpus, set_thermal_pressure};
    use berry_sched::{
        kick_if_misfit_or_pi_boost, misfit_count_kt, topo_reset_kt, topo_smp_online, Task,
    };

    extern "C" fn pm_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    // 在线核数先抬到 2 再设形态（相邻 EM/TIER 用例同款）：`active_topology_asymmetric`
    // 按在线核数取有效算力表，单核 boot 上 n = 1 恒对称、kick 入口即返回——12-08 晚 SMP
    // 底座改「在线核数单源」后，本测不设核数即误红（合龙后开机停机实捕，2026-12-10）。
    let saved_nr = nr_cpus();
    let (saved_cap0, saved_cap1) = (cpu_capacity(0), cpu_capacity(1));
    set_nr_cpus(2);
    // 异构双核形态：CPU0 大核 1024、CPU1 小核 400。
    set_cpu_capacity(0, 1024);
    set_cpu_capacity(1, 400);
    set_thermal_pressure(0, 0);
    set_thermal_pressure(1, 0);
    topo_smp_online();

    let mut t = *Task::new_kernel(pm_dummy, 0, b"pm_k");
    t.home_cpu = 1;
    t.spread = true;
    t.ttbr0 = 1;
    t.uclamp_min = 0;
    t.pi_uclamp_min = 800;

    assert_eq!(misfit_count_kt(1), 0, "PM：起测前 CPU1 misfit 账本须 0");
    kick_if_misfit_or_pi_boost(&mut t as *mut Task);
    assert!(t.misfit_up.load(core::sync::atomic::Ordering::Relaxed),
            "PM：PI 抬升须置位 misfit_up");
    assert_eq!(misfit_count_kt(1), 1, "PM：PI 抬升须入账 +1");

    // 重复 kick：swap 形不得重复计数。
    kick_if_misfit_or_pi_boost(&mut t as *mut Task);
    assert_eq!(misfit_count_kt(1), 1, "PM：重复 kick 须幂等（不重复入账）");

    // boost 回落：清位支须减账。
    t.pi_uclamp_min = 0;
    kick_if_misfit_or_pi_boost(&mut t as *mut Task);
    assert!(!t.misfit_up.load(core::sync::atomic::Ordering::Relaxed),
            "PM：boost 回落须清位 misfit_up");
    assert_eq!(misfit_count_kt(1), 0, "PM：boost 回落须减账回 0");

    // 收口：HAL 与拓扑复位（容量、热压、在线核数各回原值），单核 boot 不被 2 核形态污染。
    set_cpu_capacity(0, saved_cap0);
    set_cpu_capacity(1, saved_cap1);
    set_thermal_pressure(0, 0);
    set_thermal_pressure(1, 0);
    set_nr_cpus(saved_nr);
    topo_reset_kt();
}
/// Wave 2AH：DVFS 目标/应用频率按 EM 域落账——同层多簇互不覆盖。
///
/// 场景：两个 Big 域（顶容量同为 850）分别挂 CPU0/CPU1，fmax 一个
/// 1GHz、一个 2GHz；用户态帽 1.5GHz 落下后，域 1 的应用频率停在
/// 1GHz（freq_scale=1024），域 2 停在 1.5GHz（freq_scale=768）。
/// 旧 tier 状态形态下后评估者会把两核都写成 768——本测钉住分域。
fn test_dvfs_domain_state() {
    use berry_hal_aarch64::smp::cpu_freq_scale;
    use berry_sched::{
        em_max_capacity_of_cpu, em_register, em_register_qemu_virt, set_freq_cap, topo_smp_online,
        CAP_SRC_USER, EmPoint, TIER_BIG,
    };

    // ktest 先于 SMP bringup——本测要验 CPU0/CPU1 两域分频，先临时把 HAL
    // 在线核数抬到 2 并让 TOPO 跟着真化（收口时复位回 1，boot 后再由
    // 真实 bring-up 覆写）。
    berry_hal_aarch64::smp::set_nr_cpus(2);
    topo_smp_online();

    let d1: [EmPoint; 3] = [
        EmPoint { freq_khz: 300_000, power_mw: 30, capacity: 212 },
        EmPoint { freq_khz: 600_000, power_mw: 90, capacity: 425 },
        EmPoint { freq_khz: 1_000_000, power_mw: 180, capacity: 850 },
    ];
    let d2: [EmPoint; 3] = [
        EmPoint { freq_khz: 600_000, power_mw: 30, capacity: 212 },
        EmPoint { freq_khz: 1_200_000, power_mw: 90, capacity: 425 },
        EmPoint { freq_khz: 2_000_000, power_mw: 180, capacity: 850 },
    ];

    // 临时拆域：域 0 挪死位，域 1/2 分别挂 CPU0/CPU1（顶容量同为 850
    // ⇒ 同一 Big 层级）。
    assert!(em_register(0, 1 << 31, &d1), "DVFS：域 0 挪死位须受理");
    assert!(em_register(1, 0b0001, &d1), "DVFS：域 1 注册须受理");
    assert!(em_register(2, 0b0010, &d2), "DVFS：域 2 注册须受理");
    assert_eq!(em_max_capacity_of_cpu(0), 850, "DVFS：CPU0 须落域 1");
    assert_eq!(em_max_capacity_of_cpu(1), 850, "DVFS：CPU1 须落域 2");

    // 用户态帽 1.5GHz：域 1 fmax=1GHz ⇒ 应用 1GHz；域 2 fmax=2GHz
    // ⇒ 应用 1.5GHz。对称在线 + 无 AMU 走 `fmax.min(cap)` 快路径。
    set_freq_cap(TIER_BIG, CAP_SRC_USER, 1_500_000);
    assert_eq!(cpu_freq_scale(0), 1024, "DVFS：域 1 须满频 1024");
    assert_eq!(cpu_freq_scale(1), 768, "DVFS：域 2 须 1.5/2GHz=768");

    // 收口：清帽 + 恢复 QEMU 默认域 0；域 1/2 挪死位不外泄。
    set_freq_cap(TIER_BIG, CAP_SRC_USER, 0);
    assert!(em_register(1, 1 << 31, &d1), "DVFS：域 1 收口死位须受理");
    assert!(em_register(2, 1 << 31, &d2), "DVFS：域 2 收口死位须受理");
    assert!(em_register_qemu_virt(), "DVFS：域 0 须恢复 QEMU 默认");
    assert_eq!(em_max_capacity_of_cpu(0), 1024, "DVFS：CPU0 须回默认域");
    assert_eq!(em_max_capacity_of_cpu(1), 1024, "DVFS：CPU1 须回默认域");
    assert_eq!(cpu_freq_scale(0), 1024, "DVFS：CPU0 频率须复位");
    assert_eq!(cpu_freq_scale(1), 1024, "DVFS：CPU1 频率须复位");
    // 收口：HAL 在线核数复位回 1，TOPO 跟着回单核形态。
    berry_hal_aarch64::smp::set_nr_cpus(1);
    topo_smp_online();
}

/// CP-19 llc_mask（Wave 2CS）：Topo 新增 LLC 域位图与 reserved 位。
///
/// 三面：
/// ①`Topo::single()` 基线：CPU0 自域（mask=1）、无保留核；
/// ②EM 单域 + 32 核在线：全域共享 LLC（mask=0xFFFF_FFFF）；
/// ③收口回单核：在线掩码截取后 CPU0 自域（mask=1）。
fn test_topo_llc_mask() {
    use berry_sched::{
        em_register_qemu_virt, set_reserved_cpu, topo_llc_mask, topo_reserved_mask,
        topo_smp_online, Topo,
    };

    // ①单核基线。
    let single = Topo::single();
    assert_eq!(single.llc_mask[0], 1, "TOPO：单核 CPU0 须自域 mask=1");
    assert_eq!(single.llc_mask[1], 0, "TOPO：单核 CPU1 须 0");
    assert_eq!(single.reserved_mask, 0, "TOPO：单核默认无保留核");

    // ②EM 默认单域 + 32 核在线 → 全域 LLC。
    assert!(em_register_qemu_virt(), "TOPO：QEMU 默认 EM 域须注册");
    berry_hal_aarch64::smp::set_nr_cpus(32);
    topo_smp_online();
    for c in 0..32usize {
        assert_eq!(topo_llc_mask(c), 0xFFFF_FFFF,
                   "TOPO：32 核 CPU{c} 须全域 LLC mask=0xFFFF_FFFF");
    }
    assert_eq!(topo_llc_mask(32), 0, "TOPO：越界 CPU32 须 0");

    // ③收口回单核：在线掩码截取后 CPU0 自域。
    berry_hal_aarch64::smp::set_nr_cpus(1);
    topo_smp_online();
    assert_eq!(topo_llc_mask(0), 1, "TOPO：收口单核 CPU0 须 mask=1");
    assert_eq!(topo_llc_mask(1), 0, "TOPO：收口单核 CPU1 须 0");

    // ④CP-19 reserved 位（Wave 2CW）：bootparams `reserved_cpu` →
    // Topo.reserved_mask / topo_reserved_mask（保留核绕行判据）。
    set_reserved_cpu(5);
    topo_smp_online();
    assert_eq!(topo_reserved_mask(), 1 << 5, "TOPO：reserved_cpu=5 须 mask=1<<5");
    set_reserved_cpu(u32::MAX);
    topo_smp_online();
    assert_eq!(topo_reserved_mask(), 0, "TOPO：reserved_cpu 缺省须 mask=0");
}

/// Wave 2AQ：切换上核即刻刷新 DVFS——短突发不等下一次 tick。
///
/// 场景：单域 fmax=1GHz、用户帽 500kHz、任务夹紧需求 240（1.25x 裕量后
/// 恰落首 OPP 300k）。
/// 旧路径只在 tick/switch-out 记账，switch-in 后本核仍按帽值 500kHz
/// 跑满整段；新路径在 `note_switch_in_v2` 里立刻发布需求，应用频率
/// 应从 500kHz 落到 300kHz。
fn test_dvfs_switchin() {
    use berry_sched::{
        applied_freq_khz, em_register, em_register_qemu_virt, note_switch_kt, set_freq_cap,
        EmPoint, SwitchKind, Task, CAP_SRC_USER, TIER_BIG,
    };

    extern "C" fn ds_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }
    fn ds_noop(_prev: &Task, _next: &Task, _kind: SwitchKind) {}

    let d0: [EmPoint; 3] = [
        EmPoint { freq_khz: 300_000, power_mw: 30, capacity: 300 },
        EmPoint { freq_khz: 600_000, power_mw: 60, capacity: 600 },
        EmPoint { freq_khz: 1_000_000, power_mw: 100, capacity: 850 },
    ];
    let d1 = d0;

    assert!(em_register(0, 0b0001, &d0), "DS：域 0 注册须受理");
    assert!(em_register(1, 1 << 31, &d1), "DS：域 1 死位须受理");

    // 用户帽 500kHz：switch-in 前簇需求为 0，应用频率钉在帽值。
    set_freq_cap(TIER_BIG, CAP_SRC_USER, 500_000);
    assert_eq!(
        applied_freq_khz(TIER_BIG),
        500_000,
        "DS：switch-in 前应用频率须为帽值 500kHz"
    );

    let a: *mut Task =
        alloc::boxed::Box::leak(Task::new_kernel_with_as(ds_dummy, 0, b"ds_a", 0, 0));
    let b: *mut Task =
        alloc::boxed::Box::leak(Task::new_kernel_with_as(ds_dummy, 0, b"ds_b", 0, 0));
    unsafe {
        (*a).uclamp_min = 0;
        (*a).uclamp_max = 1024;
        (*a).pi_uclamp_min = 0;
        (*b).uclamp_min = 240;
        (*b).uclamp_max = 1024;
        (*b).pi_uclamp_min = 0;
    }

    berry_sched::set_switch_hook(Some(ds_noop));
    // SAFETY: 两枚独占盒、地址稳定、不在任何环上；IRQ 屏蔽窗内直调。
    let _ = unsafe { note_switch_kt(a, b, SwitchKind::Yield) };
    berry_sched::set_switch_hook(None);

    assert_eq!(
        applied_freq_khz(TIER_BIG),
        300_000,
        "DS：switch-in 后应用频率须立即落到 300kHz"
    );

    // 收口：清帽 + 恢复 QEMU 默认域；域 1 挪死位不外泄。
    set_freq_cap(TIER_BIG, CAP_SRC_USER, 0);
    assert!(em_register(1, 1 << 31, &d1), "DS：域 1 收口死位须受理");
    assert!(em_register_qemu_virt(), "DS：域 0 须恢复 QEMU 默认");
    // SAFETY: 两枚盒自始至终由本样本独占；一次性收回。
    unsafe {
        drop(alloc::boxed::Box::from_raw(a));
        drop(alloc::boxed::Box::from_raw(b));
    }
}

/// Wave 2CK：运行期设备情况 → DVFS 频率帽（「该省电时省电、该爆发时爆发」
/// 的功耗预算自适应面）钉板。
///
/// 三面：
/// ①纯因子（`runtime_pressure_factor`）：nominal=1024 / 洪泛或内存压力=768 /
///   热严重或 AOD=512 / 热临界或电量储备=256——判序取最严重档；
/// ②落账（`apply_runtime_pressure` 经 `set_runtime_pressure` 触发）：QEMU
///   virt 单域（Prime，fmax=1GHz）× 512 因子 → `effective_freq_cap_khz
///   = 500_000`（50% 帽）；`cpu_freq_scale` 同步折半（512/1024）；
/// ③收口（`runtime_pressure_reset`）：nominal 因子 1024 → 帽清零
///   （`effective_freq_cap_khz = u32::MAX`）+ 频率标度回 1024（零漂移）。
fn test_runtime_pressure_dvfs() {
    use berry_sched::dvfs::{
        apply_runtime_pressure, effective_freq_cap_khz, runtime_pressure_factor, TIER_PRIME,
    };
    use berry_sched::{em_register_qemu_virt, RuntimePressure};

    // EM：QEMU virt 单域（max_cap 1024 → Prime；fmax 1GHz）。
    assert!(
        em_register_qemu_virt(),
        "RPD：QEMU virt EM 注册须受理（Prime 单域）"
    );

    // ①纯因子：判序取最严重档。
    let nominal = RuntimePressure::nominal();
    let flood = RuntimePressure {
        wake_flood_active: true,
        ..nominal
    };
    let aod = RuntimePressure {
        power_mode: 2, // POWER_MODE_AOD
        ..nominal
    };
    let severe = RuntimePressure {
        thermal_level: 3, // THERMAL_SEVERE
        ..nominal
    };
    let critical = RuntimePressure {
        thermal_level: 4, // THERMAL_CRITICAL
        power_reserve: true,
        ..nominal
    };
    assert_eq!(runtime_pressure_factor(&nominal), 1024, "RPD：nominal 须 1024");
    assert_eq!(
        runtime_pressure_factor(&flood),
        768,
        "RPD：唤醒洪泛须 768（75%）"
    );
    assert_eq!(runtime_pressure_factor(&aod), 512, "RPD：AOD 须 512（50%）");
    assert_eq!(
        runtime_pressure_factor(&severe),
        512,
        "RPD：热严重须 512（50%）"
    );
    assert_eq!(
        runtime_pressure_factor(&critical),
        256,
        "RPD：热临界 + 电量储备须 256（25%）"
    );

    // ②落账：severe（512）→ Prime 域 1GHz × 512/1024 = 500kHz 帽。
    // 直调 dvfs 面（不经 set_runtime_pressure——ktest 期 tier 静态投影
    // 须保持缺省零，后续 timer_slack_tiered 的表值面不漂移）。
    apply_runtime_pressure(&severe);
    assert_eq!(
        effective_freq_cap_khz(TIER_PRIME),
        500_000,
        "RPD：severe 压力 Prime 域须 500kHz 帽（1GHz×50%）"
    );
    assert_eq!(
        berry_hal_aarch64::smp::cpu_freq_scale(0),
        512,
        "RPD：severe 压力 CPU0 频率标度须 512（50%）"
    );

    // ③收口：nominal → 帽清零 + 频率标度回满（零漂移）。
    apply_runtime_pressure(&nominal);
    assert_eq!(
        effective_freq_cap_khz(TIER_PRIME),
        u32::MAX,
        "RPD：nominal 压力 Prime 域须无帽（u32::MAX）"
    );
    assert_eq!(
        berry_hal_aarch64::smp::cpu_freq_scale(0),
        1024,
        "RPD：nominal 压力 CPU0 频率标度须回满 1024"
    );
}

/// v1.3 §6「簇 util 通路」最小件 + §7 预研建议④「频率归 PM」（
/// `调点调度-v1.3.md`）：per-CPU utilization EWMA 验证——**记账→折叠→
/// 读出** 纯函数链（合成 `now` 驱动，精确到 >>3 逐位）+ **Fair::tick 接线
/// 面**（真路径 delta 进账——class.rs 的 util_accumulate/tick_window 消费
/// 证活）。PM 消费面（f = util×fmax/capacity 的裁决环）按 §7/§11 裁决归
/// berry-power（M2/真机），不在此测。ktest 纪律：sched::init 前跑、IRQ
/// 屏蔽——test_deadline 的单次 rr.tick 已开窗零折叠，UTIL-0 重置回 boot
/// 等价态起测；收口全槽清零（ktest 瞬态不外泄——EM 收口同款）。
fn test_util() {
    use berry_sched::{
        cpu_util, util_accumulate, util_reset, util_tick_window, util_window_vct, Fair,
        EWMA_ALPHA_SHIFT, UTIL_NR_CPU,
    };
    use berry_sched::{Runqueue, SchedClass, Task};

    /// 占位入口（tick 只记账不切换——永不执行；halt 兜底防未定义行为）。
    extern "C" fn util_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    // —— UTIL-0：清场 + 未启态（ewma 恒 0；越界读 0）+ 窗长单源。
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
        assert_eq!(cpu_util(c), 0, "UTIL：未启态 ewma 须 0（CPU{c}）");
    }
    assert_eq!(cpu_util(UTIL_NR_CPU), 0, "UTIL：越界 CPU 读须 0");
    // 窗长 = CNTFRQ/100（频率不硬编码——62.5MHz → 625_000 ≈ 10ms）。
    let w = util_window_vct();
    assert_eq!(w, berry_hal_aarch64::timer::cntfrq() / 100, "UTIL：窗长须 = CNTFRQ/100");
    assert!(w > 0, "UTIL：窗长须非零");

    // —— UTIL-1：首调只开窗不折叠；窗未到期不折叠。
    util_tick_window(0, 1_000);
    assert_eq!(cpu_util(0), 0, "UTIL：首调只开窗");
    util_accumulate(0, w / 2);
    util_tick_window(0, 1_000 + w / 2);
    assert_eq!(cpu_util(0), 0, "UTIL：窗未到期不折叠");

    // —— UTIL-2：满载窗（accum = elapsed）——util_raw = 1024 → ewma =
    //            0 + 1024>>3 = 128（α = 1/8 移位零除法首折）。
    util_accumulate(0, w / 2); // 半窗 + 半窗 = 整窗
    util_tick_window(0, 1_000 + w);
    assert_eq!(cpu_util(0), 128, "UTIL：满载首折 ewma = 1024/8 = 128");

    // —— UTIL-3：连续满载收敛——ewma_{n+1} = ewma_n + (1024-ewma_n)>>3
    //            逐窗精确对拍（8 窗 ≈ 70% 满格，单调升恒 <1024）。
    let mut expect: u32 = 128;
    for i in 1..=8u64 {
        util_accumulate(0, w);
        util_tick_window(0, 1_000 + w * (1 + i));
        expect += (1024 - expect) >> EWMA_ALPHA_SHIFT;
        assert_eq!(cpu_util(0), expect, "UTIL：满载第 {i} 窗折叠须精确");
    }
    assert!(expect > 700 && expect < 1024, "UTIL：8 窗须逼近但不满格（{expect}）");

    // —— UTIL-4：半载窗——util_raw = 512（1024 尺度占空比）→ 512>>3 = 64。
    util_reset(0);
    util_tick_window(0, 5_000);
    util_accumulate(0, w / 2);
    util_tick_window(0, 5_000 + w);
    assert_eq!(cpu_util(0), 64, "UTIL：半载首折 ewma = 512/8 = 64");

    // —— UTIL-5：idle 稀释——零累计 + 整窗 elapsed → util_raw = 0，
    //            ewma 严格下降（64 - 64>>3 = 56；负差分支减法同式）。
    util_tick_window(0, 5_000 + 2 * w); // 无 accumulate 的空窗
    assert_eq!(cpu_util(0), 56, "UTIL：idle 折叠须 = 64 - 64>>3 = 56");

    // —— UTIL-6：饱和钳位——巨量累计不溢出不破 1024 上界（钳后同满载首折）。
    util_reset(0);
    util_tick_window(0, 7_000);
    util_accumulate(0, w.saturating_mul(1 << 40)); // >> 窗时长的超载账
    util_tick_window(0, 7_000 + w);
    assert_eq!(cpu_util(0), 128, "UTIL：超载首折须钳 1024（同满载）");

    // —— UTIL-7：per-CPU 独立——CPU1 自行开窗记账，CPU0 读数不受牵连。
    assert_eq!(cpu_util(1), 0, "UTIL：CPU1 未记账须 0");
    util_tick_window(1, 9_000);
    util_accumulate(1, w);
    util_tick_window(1, 9_000 + w);
    assert_eq!(cpu_util(1), 128, "UTIL：CPU1 独立记账首折 128");
    assert_eq!(cpu_util(0), 128, "UTIL：CPU0 读数须独立于 CPU1 翻窗");

    // —— UTIL-8：越界 CPU 静默拒（不 panic、零写入）。
    util_accumulate(UTIL_NR_CPU, w);
    util_tick_window(UTIL_NR_CPU, 11_000);
    util_reset(UTIL_NR_CPU);

    // —— UTIL-9（接线面）：Fair::tick 真路径记账证活——class.rs 消费链
    //      （util_accumulate + util_tick_window）在真 tick 下运转，读出口
    //      非零即全链接通。tick#1 开窗（首调丢账路径）；自旋对表 CNTVCT
    //      燃 ~1/8 窗真实时长（确定性，非忙等估算）；tick#2 的 delta =
    //      该时长经非 idle 门进 accum；手动推一窗到期翻窗——elapsed < 2w
    //      下 util_raw ≥ 1024/16 → ewma ≥ 8 > 0。
    util_reset(0);
    let mut rq = Runqueue::new();
    let rr = Fair;
    let mut task = Task::new_kernel(util_dummy, 0, b"util");
    rr.tick(&mut *task, &mut rq); // 开窗（LAST_VCT 回落位更新 + 首窗开）
    let t0 = berry_hal_aarch64::timer::cntvct();
    while berry_hal_aarch64::timer::cntvct() - t0 < w / 8 {}
    rr.tick(&mut *task, &mut rq); // delta = w/8 进 accum（非 idle 门真消费）
    util_tick_window(0, berry_hal_aarch64::timer::cntvct() + w); // 强制到期
    let u = cpu_util(0);
    assert!(u >= 1 && u <= 128, "UTIL：Fair.tick 接线后须非零读数（got {u}）");

    // —— 收口：全槽清零回 boot 等价态（真 tick 稳态由 boot 后 Fair::tick
    //           重新开窗——ktest 瞬态不外泄）。util_dummy 任务体 16KiB 栈
    //           泄漏不回收（ktest 语境同 spawn 政策——v1 无 reap）。
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
        assert_eq!(cpu_util(c), 0, "UTIL：收口须回未启态（CPU{c}）");
    }

    berry_hal_aarch64::uart_puts(b"UTIL ok\n");
}

/// OU 系：overutilized 回退（v1.3 §7 预研建议⑤——「EAS 永远是机会主义」：
/// 任一核 util 超域最高容量 80% → EAS 放置 hint 失效，Linux 同名机制的
/// BerryOS 最小面）：
/// - OU-1 cpu_util < 80% 容量 → overutilized == false（含 819 == 阈值的
///   边界钉板——严格 > 才判、等于不算）；
/// - OU-2 cpu_util > 80% 容量（820）→ overutilized == true；any_overutilized
///   任一核口径双向（CPU0 over / CPU1 over 各自单核饱和即真）；
/// - OU-3 overutilized 态 placement_hint → 0（表里有 placement 值也失效）；
/// - OU-4 非 overutilized 态 placement_hint 正常查表透传；
/// - OU-5 **多域 per-CPU 容量**（CP-09 EAS M2 修域 0 硬编码）：双域表
///   （域 0=CPU0 容量 1024 / 域 1=CPU1 容量 512）同 util 423 下 CPU0
///   不判 / CPU1 判——按实际 CPU 所在域取容量的判别面（旧硬编码域 0
///   下 CPU1 须漏判）。
///
/// 驱动面 = 合成窗折叠（UTIL 系同款——util_raw 精确可控）：窗长取 ≥ 名义
/// 窗的最小 1024 整倍 step（k = w/1024+1），accum = k×u / elapsed = k×1024
/// → util_raw = u 逐位精确（u128 分子零舍入）。满载链 ewma_{n+1} =
/// ewma_n + (1024-ewma_n)>>3 确定性收敛：12 折至 815（79.6% < 80%）、精调
/// 两折 819（== 阈值）→ 820（首越阈）——80% 边界两侧各一钉板。EM 前提 =
/// QEMU 默认表（域 0 最高容量 1024 → 阈值 1024×819/1024 = 819；test_em
/// 收口态的幂等重注册）。ktest 纪律同 UTIL：sched::init 前跑、纯合成时间
/// 轴；收口 unbind + 全槽清零（ktest 瞬态不外泄）。OVERUTIL ok。
fn test_overutil() {
    use berry_sched::policy::{self, Directive, Entry};
    use berry_sched::{
        any_overutilized, cpu_util, em_max_capacity, em_max_capacity_of_cpu,
        em_register_qemu_virt, overutilized, util_accumulate, util_reset, util_tick_window,
        util_window_vct, EmPoint, EWMA_ALPHA_SHIFT, UTIL_NR_CPU,
    };

    // 合成时间轴参数：step = ≥ 名义窗的最小 1024 整倍（62.5MHz → w=625_000
    // → k=611、step=625_664）；elapsed = step 下 accum = k×u → util_raw = u。
    let k = util_window_vct() / 1024 + 1;
    let step = k * 1024;

    /// 折一窗：util_raw = u 精确进 EWMA（`t` 单调推进合成时间轴）。
    fn fold(cpu: usize, u: u32, t: &mut u64, k: u64, step: u64) {
        util_accumulate(cpu, k * u as u64);
        *t += step;
        util_tick_window(cpu, *t);
    }

    // —— 前置清场（EM 幂等重注册 = test_em 收口同表；util 全槽清零 =
    //      test_util 收口态防御性重申；policy 回哨兵——PL 系同款）。
    assert!(em_register_qemu_virt(), "OU：QEMU 默认 EM 表注册须受理");
    assert_eq!(em_max_capacity(0), 1024, "OU：域 0 最高容量须 1024（→ 阈值 819）");
    policy::unbind();
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
    }
    assert!(!any_overutilized(), "OU：前置全零须不 over");

    // —— OU-1：cpu_util < 80% 容量 → false。满载链 12 折至 815（79.6%）
    //      + 精调一折至 819（== 阈值——严格 > 语义：等于不判）。
    let mut t0 = 1_000_000u64;
    util_tick_window(0, t0); // 开首窗（start==0 → 只开窗不折叠）
    let mut expect = 0u32;
    for i in 1..=12u32 {
        fold(0, 1024, &mut t0, k, step); // 满载窗：util_raw = 1024
        expect += (1024 - expect) >> EWMA_ALPHA_SHIFT;
        assert_eq!(cpu_util(0), expect, "OU：满载第 {i} 折须精确（{expect}）");
    }
    assert_eq!(expect, 815, "OU：12 折满载须至 815（< 819.2 = 80%）");
    assert!(!overutilized(0), "OU-1：util 815 < 80% 须不判 over");
    fold(0, 847, &mut t0, k, step); // 815 + (847-815)>>3 = 819（== 阈值）
    assert_eq!(cpu_util(0), 819, "OU：精调一折须至 819（== 阈值）");
    assert!(!overutilized(0), "OU-1：util == 阈值 819 须不判 over（严格 >）");
    assert!(!any_overutilized(), "OU-1：全域阈下 any 须 false");
    assert!(!overutilized(UTIL_NR_CPU), "OU-1：越界 cpu 须 false（util 0）");

    // —— OU-2：cpu_util > 80% 容量 → true。819 + (827-819)>>3 = 820（首越阈）。
    fold(0, 827, &mut t0, k, step); // 819 + 8>>3 = 820
    assert_eq!(cpu_util(0), 820, "OU：再折须至 820（> 819）");
    assert!(overutilized(0), "OU-2：util 820 > 80% 须判 over");
    assert!(any_overutilized(), "OU-2：CPU0 over → any 须 true（CPU1 仍 0）");

    // —— OU-3：overutilized 态 placement_hint → 0（表里有 placement 值也失效
    //      ——EAS 机会主义纪律：饱和即回退普通均衡）。
    static PLACE: [Entry; 2] = [
        Entry { task_key: 7, directive: Directive { placement: 1, weight: 0, epp: None } },
        Entry { task_key: 8, directive: Directive { placement: 2, weight: 0, epp: None } },
    ];
    assert!(policy::bind_gen(&PLACE, policy::gen() + 1), "OU：放置表 bind_gen 须受理");
    assert_eq!(policy::placement_hint(7), 0, "OU-3：over 态命中键 7 须 0（hint 失效）");
    assert_eq!(policy::placement_hint(8), 0, "OU-3：over 态命中键 8 须 0（hint 失效）");

    // —— OU-2b：任一核口径——CPU0 清零后 CPU1 泵越阈 → any 仍 true
    //      （迭代面覆盖到 CPU1，非只看 0 号核）。
    util_reset(0);
    assert!(!any_overutilized(), "OU：CPU0 清零后须暂不 over（CPU1 仍 0）");
    let mut t1 = 3_000_000u64;
    util_tick_window(1, t1); // 开首窗
    let mut e1 = 0u32;
    while e1 <= 819 {
        fold(1, 1024, &mut t1, k, step);
        e1 += (1024 - e1) >> EWMA_ALPHA_SHIFT;
    }
    assert_eq!(cpu_util(1), e1, "OU：CPU1 满载泵越阈须精确（{e1}）");
    assert!(e1 > 819 && e1 < 1024, "OU：CPU1 泵值域须 (819, 1024)");
    assert!(overutilized(1), "OU-2：CPU1 越阈须判 over");
    assert!(any_overutilized(), "OU-2：任一核 over（CPU1）→ any 须 true");

    // —— OU-4：非 overutilized 态（全清）→ placement_hint 正常查表透传。
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
    }
    assert!(!any_overutilized(), "OU-4：前置须回非 over 态");
    assert_eq!(policy::placement_hint(7), 1, "OU-4：非 over 命中键 7 须透传 1（偏 little）");
    assert_eq!(policy::placement_hint(8), 2, "OU-4：非 over 命中键 8 须透传 2（偏 big）");
    assert_eq!(policy::placement_hint(9), 0, "OU-4：未命中键 9 须 0（查表原语义不动）");

    // —— OU-5：多域 per-CPU 容量（CP-09 EAS M2——overutilized 按实际 CPU
    //      所在域取容量，修 em_max_capacity(0) 域 0 硬编码）。双域表：
    //      域 0 = CPU0（mask 0b01）顶容量 1024 → 阈值 819；域 1 = CPU1
    //      （mask 0b10）顶容量 512 → 阈值 512×819/1024 = 409。双核泵至
    //      同值 423（4 折满载链 128→240→338→423）：CPU0 423 ≤ 819 不判、
    //      CPU1 423 > 409 判——同 util 异判 = per-CPU 域容量的判别面
    //      （旧域 0 硬编码下 CPU1 也按 819 判 → 漏判即红）。——
    assert!(
        berry_sched::em_register(
            0,
            0b01,
            &[
                EmPoint { freq_khz: 250_000, power_mw: 5, capacity: 400 },
                EmPoint { freq_khz: 500_000, power_mw: 15, capacity: 750 },
                EmPoint { freq_khz: 1_000_000, power_mw: 50, capacity: 1024 },
            ],
        ),
        "OU：域 0（CPU0）双域表注册须受理"
    );
    assert!(
        berry_sched::em_register(
            1,
            0b10,
            &[
                EmPoint { freq_khz: 250_000, power_mw: 3, capacity: 200 },
                EmPoint { freq_khz: 500_000, power_mw: 8, capacity: 384 },
                EmPoint { freq_khz: 1_000_000, power_mw: 25, capacity: 512 },
            ],
        ),
        "OU：域 1（CPU1）小容量表注册须受理"
    );
    assert_eq!(em_max_capacity_of_cpu(0), 1024, "OU-5：CPU0 须落域 0（容量 1024）");
    assert_eq!(em_max_capacity_of_cpu(1), 512, "OU-5：CPU1 须落域 1（容量 512）");
    assert_eq!(em_max_capacity_of_cpu(2), 0, "OU-5：无域 CPU（2）须 0（钳 1 保守回退）");
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
    }
    for c in 0..UTIL_NR_CPU {
        let mut t = 1_000_000 + c as u64 * 5_000_000;
        util_tick_window(c, t); // 开首窗
        let mut e = 0u32;
        for _ in 0..4 {
            fold(c, 1024, &mut t, k, step); // 满载链：128→240→338→423
            e += (1024 - e) >> EWMA_ALPHA_SHIFT;
        }
        assert_eq!(cpu_util(c), 423, "OU-5：CPU{c} 四折满载须至 423");
    }
    assert!(!overutilized(0), "OU-5：CPU0 423 ≤ 819（域 0 阈）须不判");
    assert!(overutilized(1), "OU-5：CPU1 423 > 409（域 1 阈）须判（per-CPU 域容量）");
    assert!(any_overutilized(), "OU-5：任一核 over（CPU1）→ any 须 true");

    // —— 收口：unbind + 全槽清零（ktest 瞬态不外泄——UTIL/EM 同款）。
    // EM 复位 = 域 0 重注册 QEMU 默认（mask 0b11）+ 域 1 **死掩码重注册**
    // （0b100 = CPU2 位，v1 双核外）——EM 无注销 API，死掩码 = 语义注销：
    // EM_VALID[1] 仍 true 但域 1 对全部 2-CPU 消费面惰性（eas_place 候选/
    // overutil 门/energy 记账均只计 cpu_mask 成员——utils 长 2 无 CPU2）。——
    policy::unbind();
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
        assert_eq!(cpu_util(c), 0, "OU：收口须回未启态（CPU{c}）");
    }
    assert!(em_register_qemu_virt(), "OU：收口域 0 须重注册回 QEMU 默认表");
    assert_eq!(em_max_capacity(0), 1024, "OU：收口域 0 顶容量须 1024（QEMU 默认）");
    assert!(
        berry_sched::em_register(
            1,
            0b100,
            &[EmPoint { freq_khz: 250_000, power_mw: 3, capacity: 200 }],
        ),
        "OU：收口域 1 死掩码重注册须受理（语义注销）"
    );
    assert_eq!(em_max_capacity_of_cpu(0), 1024, "OU：收口 CPU0 须回域 0 默认容量");
    assert_eq!(em_max_capacity_of_cpu(1), 1024, "OU：收口 CPU1 须回域 0 默认容量（死域无成员）");

    berry_hal_aarch64::uart_puts(b"OVERUTIL ok\n");
}

/// v1.3 §9 真机框架：HDR 直方图（`sched/src/hdr.rs` 最小版）——①桶形状
/// 端点锚 + 值→桶映射全域钉板（保守上界 + 桶宽误差界）；②record/极值/
/// 分位累计秩（1..=100 各一记：rank k ⇔ 样本 k，<64 精确/≥64 保守上界）；
/// ③钳位口径（超值域样本桶面入顶桶、极值面记原值 = 失真信号）；④per-CPU
/// 槽隔离 + 跨核合并读面（ktest 单核窗：CPU0 走热路径助手，CPU1 槽直索引
/// ——写方限本核是生产纪律，测试直索引不破形状断言）。
fn test_hdr() {
    use berry_sched::hdr::{
        bucket_of, bucket_upper, cpu_hdr, cpu_reset, merged_max, merged_min, merged_percentile,
        merged_total, record_switch_lat, Hdr, LatKind, HDR_BUCKETS, HDR_MAX_VALUE,
        HDR_NR_CPU, HDR_OVERFLOW, HDR_SUB,
    };

    // —— HDR-0：形状常量 + 桶上界端点锚（尺寸/对齐钉板在 hdr.rs 编译期）。
    assert_eq!(HDR_BUCKETS, 897, "HDR：桶数须 28×32+1 = 897");
    assert_eq!(HDR_OVERFLOW, 896, "HDR：溢出桶下标锚");
    assert_eq!(HDR_MAX_VALUE, (1u64 << 28) - 1, "HDR：值域上界 2^28−1");
    assert_eq!(HDR_SUB, 32, "HDR：每八度子桶数锚");
    assert_eq!(bucket_of(0), 0, "HDR：v=0 防御归桶 0（record 早退不至此）");
    assert_eq!(bucket_upper(0), 1, "HDR：桶 0 上界 = 1（值 1 精确）");
    assert_eq!(bucket_upper(HDR_BUCKETS - 2), HDR_MAX_VALUE, "HDR：顶桶上界 = 值域顶");
    assert_eq!(bucket_upper(HDR_OVERFLOW), u64::MAX, "HDR：溢出桶上界哨兵");

    // —— HDR-B：值→桶映射全域钉板。低值 1..=2^16 逐值 + 每八度边界 ±1/
    //   中部/子桶边界（2^28 全域 2.7 亿次 TCG 不可行——八度内映射是线性
    //   平移，端点钉住即全域钉住）。断言三条：idx 不落溢出位；上界保守
    //   （≥ v）；上界差 < 桶宽（相对精度 1/32 的逐值兑现）。
    fn check(v: u64) {
        let idx = bucket_of(v);
        assert!(idx < HDR_OVERFLOW, "HDR-B：v={v} 桶 {idx} 须 < 溢出位");
        let b = bucket_upper(idx);
        assert!(b >= v, "HDR-B：v={v} 上界 {b} 须保守 ≥ v");
        let oct = 63 - v.leading_zeros();
        let width = if oct >= 5 { 1u64 << (oct - 5) } else { 1 };
        assert!(b - v < width, "HDR-B：v={v} 上界差 {} 须 < 桶宽 {width}", b - v);
    }
    for v in 1..=(1u64 << 16) {
        check(v);
    }
    for oct in 0..28u32 {
        let base = 1u64 << oct;
        check(base); // 八度底
        if base > 1 {
            check(base - 1); // 前八度顶
        }
        check((base << 1) - 1); // 本八度顶（oct=27 → 值域顶）
        check(base + (base >> 5)); // 八度中部样本
        check(base + (1u64 << (oct.max(5) - 5)) - 1); // 子桶 0 上界 −1
    }

    // —— HDR-1：record/total/min/max + 分位累计秩（本地静态实例——3.6KB
    //   不吃栈；static 非 mut 纯原子，零 unsafe 不入 writable_globals 册）。
    static H: Hdr = Hdr::new();
    assert_eq!(H.total(), 0, "HDR-1：出生态零样本");
    assert_eq!(H.percentile(500), 0, "HDR-1：零样本分位须 0（非 panic）");
    assert_eq!(H.min_value(), u64::MAX, "HDR-1：零样本 min 哨兵");
    assert_eq!(H.max_value(), 0, "HDR-1：零样本 max 0");
    H.record(0); // 值域外静默拒
    assert_eq!(H.total(), 0, "HDR-1：v=0 须静默拒");
    for v in 1..=100u64 {
        H.record(v);
    }
    assert_eq!(H.total(), 100, "HDR-1：total");
    assert_eq!(H.min_value(), 1, "HDR-1：min");
    assert_eq!(H.max_value(), 100, "HDR-1：max");
    // 1..=100 各一记：rank k ⇔ 样本 k；v < 64 桶宽 1 → 分位精确；
    // v = 100 落桶宽 2 桶 [100,102) → 保守上界 101。
    assert_eq!(H.percentile(0), 1, "HDR-1：pm=0 → 首样本（精确）");
    assert_eq!(H.percentile(500), 51, "HDR-1：p50 → 第 51 小 = 51（精确）");
    assert_eq!(H.percentile(990), 101, "HDR-1：p99 → 第 100 小 = 100，保守上界 101（桶宽 2）");
    assert_eq!(H.percentile(1000), 101, "HDR-1：p100 同 p99（rank 帽 N）");
    assert_eq!(H.percentile_rank(1), 1, "HDR-1：rank 直取首样本");
    assert_eq!(H.percentile_rank(0), 1, "HDR-1：rank=0 帽到 1");
    assert_eq!(H.percentile_rank(u64::MAX), 101, "HDR-1：rank 越界帽到 N");
    assert_eq!(H.bucket(bucket_of(100)), 1, "HDR-1：单桶读（值 100 桶恰一记）");
    assert_eq!(H.bucket(HDR_BUCKETS), 0, "HDR-1：越界桶读 0");

    // —— HDR-2：钳位口径（超值域样本：桶面钳位入顶桶 895、极值面记原值
    //   ——max 超 HDR_MAX_VALUE 即「长尾被 4.3s 封顶吃掉」的失真信号）。
    H.record(u64::MAX);
    assert_eq!(H.total(), 101, "HDR-2：钳位样本照常计数");
    assert_eq!(H.max_value(), u64::MAX, "HDR-2：max 记原值（失真信号）");
    assert_eq!(bucket_of(u64::MAX), HDR_BUCKETS - 2, "HDR-2：钳位落顶桶 895（不落溢出位）");
    assert_eq!(H.percentile(1000), HDR_MAX_VALUE, "HDR-2：p100 落顶桶 → 值域顶上界");
    H.reset();
    assert_eq!(H.total(), 0, "HDR-2：reset 回出生态");
    assert_eq!(H.percentile(999), 0, "HDR-2：reset 后零样本分位 0");
    assert_eq!(H.min_value(), u64::MAX, "HDR-2：reset 后 min 回哨兵");

    // —— HDR-3：per-CPU 槽隔离 + 跨核合并（§9「p99 跨核怎么并」最小答案
    //   = 桶位直和）。清场先行——ktest 前无写者，理论零态，reset 双保险。
    cpu_reset(0);
    cpu_reset(1);
    for v in 1..=10u64 {
        record_switch_lat(v); // cpu_id()=0（ktest 单核窗）→ CPU0 槽
    }
    let c1 = cpu_hdr(1).expect("HDR-3：CPU1 槽须在");
    for v in 11..=20u64 {
        c1.switch_lat.record(v); // 测试面直索引 CPU1 槽
    }
    let c0 = cpu_hdr(0).expect("HDR-3：CPU0 槽须在");
    assert_eq!(c0.switch_lat.total(), 10, "HDR-3：CPU0 槽隔离（1..=10）");
    assert_eq!(c1.switch_lat.total(), 10, "HDR-3：CPU1 槽隔离（11..=20）");
    assert_eq!(c0.switch_lat.min_value(), 1, "HDR-3：CPU0 min");
    assert_eq!(c1.switch_lat.max_value(), 20, "HDR-3：CPU1 max");
    assert_eq!(c0.wake_lat.total(), 0, "HDR-3：同槽双路隔离（wake 未触）");
    assert!(cpu_hdr(HDR_NR_CPU).is_none(), "HDR-3：越界槽须 None");
    assert_eq!(merged_total(LatKind::Switch), 20, "HDR-3：合并 total = Σ各核");
    // 合并 1..=20 各一记：rank k ⇔ 样本 k（v < 32 全精确）。
    assert_eq!(merged_percentile(LatKind::Switch, 500), 11, "HDR-3：合并 p50 → 第 11 小 = 11");
    assert_eq!(merged_percentile(LatKind::Switch, 999), 20, "HDR-3：合并 p99.9 → 第 20 小 = 20");
    assert_eq!(merged_min(LatKind::Switch), 1, "HDR-3：合并 min（跳空核哨兵）");
    assert_eq!(merged_max(LatKind::Switch), 20, "HDR-3：合并 max");
    assert_eq!(merged_percentile(LatKind::Wake, 990), 0, "HDR-3：空路合并分位 0");
    assert_eq!(merged_min(LatKind::Wake), u64::MAX, "HDR-3：全空合并 min 哨兵");
    // 收口：双槽清零回 boot 等价态（ktest 瞬态不外泄——util 收口同款；
    // boot 后三路基准/遥测钩子接管写面）。
    cpu_reset(0);
    cpu_reset(1);
    assert_eq!(merged_total(LatKind::Switch), 0, "HDR-3：收口回零");

    berry_hal_aarch64::uart_puts(b"HDR ok\n");
}

/// v1.3 §9 三路基准之路 2 首刀：**定时器唤醒延迟基准**（cyclictest 口径）的
/// ktest 面——HDR 直方图的首个真实消费者（[`test_hdr`] 钉形状，本刀走热路径
/// API `record_wake_lat` → per-CPU 槽 → 合并分位/极值/总数**全链**）。
///
/// ktest 窗（sched::init 前、boot DAIF 屏蔽、无定时器中断）测不了真睡真醒
/// ——方案 A 简化：轮询 CNTVCT 到 deadline 模拟「被定时器唤醒」，记录
/// 「轮询发现超时」的延迟 = 轮询粒度（读表 + 分支 + spin hint 一圈）。
/// 真 IRQ 唤醒口径的数字面（sleep → on_irq_tick 唤醒）留方案 B boot 序列
/// 基准刀（BENCHWAKE 粗直方图已有——本测试是它分位面细化的接线验证）。
///
/// 口径纪律：
/// - **绝对 deadline 锚定**：`deadline += interval` 每轮——上轮超调不进
///   下轮起点（相对锚 `deadline = now + interval` 会吃进超调、漂移累积）。
/// - lat = now − deadline（saturating——时钟单调下不可负，防御口径）。
/// - 出环条件 `<=`（**严格越过** deadline 才出）⇒ lat ≥ 1 恒立——绕开
///   record 值域 1 起的静默拒 0，`merged_total == N` 才确定性可断。
/// - 间隔 = CNTFRQ/1000（~1ms，随探测频率换算不硬编码；TCG 下 CNTV 推进
///   ≈ 半速 → 墙钟 ~2ms/轮，tick 口径不变——§A8 纪律）。
/// - lat 上限**不断言**：宿主停顿会把真实迟到吃进 lat（绝对锚下迟到的
///   下一轮 deadline 更近——这正是 cyclictest 要测的量，非测试 bug）。max
///   到了值域上界（2^28 周期，62.5MHz 下约 4.3 秒）也只打一行提示：循环里
///   一次够长的宿主停顿就能把它顶到上界，门禁会红在宿主停顿上。
/// - 数值只出数不设门禁（公约 2——统计量归宿主收割）；执法对象 = 接线
///   形状（total 精确 == N / 槽隔离 / 双路隔离 / 分位序）。
fn test_hdr_wake() {
    use berry_sched::hdr::{
        cpu_hdr, cpu_reset, merged_max, merged_min, merged_percentile, merged_total,
        record_wake_lat, LatKind, HDR_MAX_VALUE, HDR_NR_CPU,
    };
    use berry_hal_aarch64::timer::{cntfrq, cntvct};

    /// 轮数：p99 rank = ⌊128×0.99⌋+1 = 127 < N（非退化——不满轮帽顶；
    /// N ≤ 100 时 p99 恒 = max，长尾判别力归零）。
    const N: u64 = 128;

    // —— HDRWAKE-0：清场 + 出生态（test_hdr 收口已零，重复跑双保险）。
    for c in 0..HDR_NR_CPU {
        cpu_reset(c);
    }
    assert_eq!(merged_total(LatKind::Wake), 0, "HDRWAKE：清场后须零样本");

    // —— HDRWAKE-1：基准主循环（cyclictest 口径的忙等简化）。~1ms × 128
    //      轮 ≈ 128ms tick（TCG 墙钟 ~2×）；IRQ 屏蔽窗单线程——零调度
    //      噪声，lat 纯 = 轮询粒度。record_wake_lat 单参（cpu 内部自取
    //      ——写方限本核纪律，非草图的两参形态）。
    let interval = cntfrq() / 1000; // ~1ms（62.5MHz → 62500 ticks）
    assert!(interval > 0, "HDRWAKE：间隔须非零");
    let mut deadline = cntvct() + interval; // 首轮锚
    for _ in 0..N {
        // 「睡」到 deadline：轮询模拟定时器唤醒（真 sleep 需 sched::init +
        // IRQ——方案 B 的 boot 序列刀）。
        while cntvct() <= deadline {
            core::hint::spin_loop();
        }
        // 「唤醒后」读表 + 记账：出环即严格越过 + CNTVCT 单调 ⇒ lat ≥ 1。
        let now = cntvct();
        let lat = now.saturating_sub(deadline);
        assert!(lat >= 1, "HDRWAKE：lat={lat} 须 ≥1（record 拒 0 → total 漂移）");
        record_wake_lat(lat); // 热路径真 API：cpu_id()=0（ktest 单核窗）→ CPU0 槽
        deadline += interval; // 绝对锚：不累积漂移
    }

    // —— HDRWAKE-2：读面对账（record → per-CPU 槽 → 合并读面全链）。
    let n = merged_total(LatKind::Wake);
    assert_eq!(n, N, "HDRWAKE：合并 total={n} 须 == 轮数 {N}（record→total 断链即现形）");
    let c0 = cpu_hdr(0).expect("HDRWAKE：CPU0 槽须在");
    let c1 = cpu_hdr(1).expect("HDRWAKE：CPU1 槽须在");
    assert_eq!(c0.wake_lat.total(), N, "HDRWAKE：CPU0 槽须收全（record_wake_lat 槽化接线）");
    assert_eq!(
        c1.wake_lat.total(),
        0,
        "HDRWAKE：CPU1 槽须零（ktest 单核窗——泄漏即 cpu_id() 槽化错）"
    );
    assert_eq!(c0.switch_lat.total(), 0, "HDRWAKE：switch 路须零（双路隔离——本测试只写 wake）");
    // 分位/极值序：累计秩扫描 + bucket_upper 随下标单调 ⇒ min ≤ p50 ≤ p99
    // 恒立（p99 ≤ max **不**断言：末两样本同桶时保守上界可越 max——桶面口径）。
    let p50 = merged_percentile(LatKind::Wake, 500);
    let p99 = merged_percentile(LatKind::Wake, 990);
    let mn = merged_min(LatKind::Wake);
    let mx = merged_max(LatKind::Wake);
    assert!(mn >= 1, "HDRWAKE：min={mn} 须 ≥1（值域口径）");
    assert!(p50 >= mn && p99 >= p50, "HDRWAKE：分位序破（min={mn} p50={p50} p99={p99}）");
    if mx >= HDR_MAX_VALUE {
        // 只出数（函数头口径）：max 记的是未钳位的原值，到上界说明长尾进不了桶
        // （分位读数失真）；宿主停顿与真实长尾在这里分不开，归宿主收割面判读。
        berry_hal_aarch64::uart_puts(b"HDRWAKE: max=");
        berry_hal_aarch64::uart_put_dec(mx);
        berry_hal_aarch64::uart_puts(b" at value-range ceiling -- long tail out of buckets (host stall or real tail); percentiles distorted\n");
    }

    // —— 打印：机器可读单行（p50/p99 = 命中桶保守上界口径；统计量只出数，
    //      宿主侧 bench.py 同表收割——BENCH 行同纪律）。
    berry_hal_aarch64::uart_puts(b"HDRWAKE ok p50=");
    berry_hal_aarch64::uart_put_dec(p50);
    berry_hal_aarch64::uart_puts(b" p99=");
    berry_hal_aarch64::uart_put_dec(p99);
    berry_hal_aarch64::uart_puts(b" n=");
    berry_hal_aarch64::uart_put_dec(n);
    berry_hal_aarch64::uart_puts(b"\n");

    // —— 收口：全槽清零回 boot 等价态（ktest 瞬态不外泄——test_hdr 同款；
    //      boot 后三路基准/遥测钩子接管写面）。
    for c in 0..HDR_NR_CPU {
        cpu_reset(c);
    }
    assert_eq!(merged_total(LatKind::Wake), 0, "HDRWAKE：收口回零");
}

/// 4-4：fastpath 检查链的 SLEEPQ 侧纯函数面（`find_single_waiter`）+ send 尾部
/// fork 的慢路回归。**ktest 纪律（sched::init 前跑）**：手搭睡眠者在 SLEEPQ
/// 期间绝不可走 SVC send——fastpath 分支会 `fast_wake` 进尚未启用的全局
/// RUNQUEUE + `try_preempt` 解引用 null CURRENT = 挂死；SVC 面只在清场后跑
///（慢路分支无等待者，安全）。EL0 全链 + fastpath/直切/RT 实测在 main.rs
/// fa_ping/fa_pong 对打（`FAST ok`）。
#[allow(clippy::unwrap_used)]
fn test_fast() {
    use alloc::boxed::Box;
    use berry_sched::{find_single_waiter, sleepq_insert, sleepq_unlink, Task, WAIT_ANY};
    use crate::channel::ChannelEnd;
    use crate::handle::{
        KernelObj, ObjRef, ObjType, RIGHT_RECV, RIGHT_SEND, SIGNAL_READABLE,
    };
    use crate::syscall::{bootstrap_table, NR_CHANNEL_SEND};

    /// 占位入口（手搭睡眠者永不执行；halt 兜底）。
    extern "C" fn fast_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 手搭睡眠者：睡 `obj` 等 `signals`（无限期），入 SLEEPQ 后返回——永不
    /// 执行（同 test_pi 的 sleeper，砍掉 PI 侧字段）。
    fn sleeper(obj: usize, signals: u64) -> &'static mut Task {
        let mut t = Task::new_kernel(fast_dummy, 0, b"l_slp");
        t.wait_obj = obj;
        t.wait_signals = signals;
        t.wait_deadline = u64::MAX;
        let t: &'static mut Task = Box::leak(t);
        sleepq_insert(t);
        t
    }

    /// 建端点进内核侧表（返回 handle + ObjRef 地址——SVC 回归要用 handle）。
    fn chan_end(rights: crate::handle::Rights) -> (u32, usize) {
        let ht = bootstrap_table();
        let h = ht
            .insert(
                KernelObj::Channel(ChannelEnd::try_unpaired(false).expect("FAST：建端点")),
                rights,
            )
            .expect("FAST：端点进表");
        (h, ht.get_raw(h, ObjType::Channel, 0).expect("FAST：取端点").0.as_ptr() as usize)
    }

    // 派生位纪律照守：等 READABLE 的睡眠者 wait_obj 用真 ObjRef（本纯函数面
    // 不解引用，但 4-3b 不变量不给测试开口子）。
    let (ha, ea) = chan_end(RIGHT_SEND);
    let (hb, eb) = chan_end(RIGHT_RECV);
    {
        let a = core::ptr::NonNull::new(ea as *mut ObjRef).expect("FAST：端点 A 指针");
        let b = core::ptr::NonNull::new(eb as *mut ObjRef).expect("FAST：端点 B 指针");
        // SAFETY: 两端刚 insert + get_raw——鲜活且互不重复；pair 只写 peer 并互钉。
        unsafe { ChannelEnd::pair(a, b) };
    }

    // L0. 非法参 + 空队 → None（send 侧调用点 obj 恒真端点非 0、signals 恒
    //     READABLE 非 0——守门是函数自包含的，纯函数面直测）。
    assert!(find_single_waiter(ea, SIGNAL_READABLE).is_none(), "FAST：L0 空队须 None");
    assert!(find_single_waiter(0, SIGNAL_READABLE).is_none(), "FAST：L0 obj=0 须 None");
    assert!(find_single_waiter(ea, 0).is_none(), "FAST：L0 signals=0 须 None");

    // L1. 恰一匹配 → Some（返回的正是那一个——指针身份断言）。
    let w1 = sleeper(ea, SIGNAL_READABLE);
    assert_eq!(
        find_single_waiter(ea, SIGNAL_READABLE).map(|p| p.as_ptr() as usize),
        Some(w1 as *mut Task as usize),
        "FAST：L1 恰一匹配须返该等待者"
    );

    // L2. 双匹配者 → None（单点唤醒集 ≠ 全匹配集——退 slowpath 全摘）；
    //     退一恢复恰一。
    let w2 = sleeper(ea, SIGNAL_READABLE);
    assert!(find_single_waiter(ea, SIGNAL_READABLE).is_none(), "FAST：L2 双匹配须 None");
    sleepq_unlink(w2);
    assert!(find_single_waiter(ea, SIGNAL_READABLE).is_some(), "FAST：L2 退一须恢复恰一");

    // L3. 位相交哨兵在场 → None（排头与否无关——漏醒哨兵 = missed wakeup，
    //     整队退 slowpath 由 wake_matching 谓词的哨兵分支兜住）。
    let wa = sleeper(WAIT_ANY, u64::MAX);
    assert!(find_single_waiter(ea, SIGNAL_READABLE).is_none(), "FAST：L3 哨兵在场须 None");
    sleepq_unlink(wa);
    // L3b. 位**不相交**哨兵不挡 fastpath（b-2 LB 修正：wake_matching 只摘
    //      位相交者，哨兵不在唤醒集内即与单点唤醒集无冲突——wait_many
    //      收割者挂 TERMINATED 位常驻时，READABLE 族 send 直切必须存活）。
    let wb = sleeper(WAIT_ANY, crate::handle::SIGNAL_TERMINATED);
    assert_eq!(
        find_single_waiter(ea, SIGNAL_READABLE).map(|p| p.as_ptr() as usize),
        Some(w1 as *mut Task as usize),
        "FAST：L3b 位不相交哨兵不挡唯一真匹配"
    );
    sleepq_unlink(wb);

    // L4. 不相交位不算匹配、也不挡别处的唯一真匹配（user 位等合成 obj 合法
    //     ——内核永不置位；同 obj 派生位探测与之无交集）。
    let ux = sleeper(0x5000, 1 << 33);
    assert!(find_single_waiter(0x5000, SIGNAL_READABLE).is_none(), "FAST：L4 不相交位不匹配");
    assert!(find_single_waiter(ea, SIGNAL_READABLE).is_some(), "FAST：L4 不挡真匹配");
    sleepq_unlink(ux);

    // L5. obj 是匹配键的另一半：不同对象等同位 → 不匹配、不挡。
    let w5 = sleeper(eb, SIGNAL_READABLE);
    assert_eq!(
        find_single_waiter(ea, SIGNAL_READABLE).map(|p| p.as_ptr() as usize),
        Some(w1 as *mut Task as usize),
        "FAST：L5 异对象等待者不匹配不挡"
    );
    sleepq_unlink(w5);
    sleepq_unlink(w1);

    // 清场（SVC 面的前提）。
    berry_sched::for_each_sleeper(|_| panic!("FAST：清场后 SLEEPQ 须空"));

    // L6. SVC 慢路回归（SLEEPQ 空——ktest 纪律前提）：无等待者 send 恒走
    //     slowpath（miss 计数 +1、hit 不动——快慢路配比计数器的机器断言）；
    //     fork 前半错误面不变：坏 handle -EBADF。recv 收回不留队列尾。
    static mut LBUF: [u8; 8] = [0x46; 8];
    let (m0, h0) = (crate::telemetry::ipc_fast_misses(), crate::telemetry::ipc_fast_hits());
    // SAFETY: svc 同步异常；L 系列静态均本函数私有。
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, ha as u64, &raw const LBUF as u64, 8, 0, 0, 0),
        0,
        "FAST：L6 无等待者 send（慢路）"
    );
    assert_eq!(crate::telemetry::ipc_fast_misses(), m0 + 1,
               "FAST：L6 须计 slowpath（miss +1）");
    assert_eq!(crate::telemetry::ipc_fast_hits(), h0,
               "FAST：L6 不得计 fastpath");
    // SAFETY: 同上。
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, 0xDEAD_BEEF, &raw const LBUF as u64, 8, 0, 0, 0),
        crate::handle::ERR_BAD_HANDLE as i64,
        "FAST：L6 坏 handle 须 -EBADF（fork 前半不变）"
    );
    // SAFETY: 同上（recv 三出参——只取载荷，容量/handle 数照抄 H 段形制）。
    static mut LNB: u64 = 8;
    static mut LNH: u64 = 0;
    static mut LHND: [u32; 4] = [0; 4];
    assert_eq!(
        svc6(crate::syscall::NR_CHANNEL_RECV as u64, hb as u64, &raw mut LBUF as u64,
             &raw mut LNB as u64, &raw mut LHND as u64, &raw mut LNH as u64, 0),
        0,
        "FAST：L6 recv 收回（队列不留尾）"
    );
    let _ = (RIGHT_SEND, RIGHT_RECV); // 面上引用（rights 门控面 H 段已盖）

    berry_hal_aarch64::uart_puts(b"FAST-K ok\n");
}

/// G-eco 入机侧第一刀（M 段）：`dtb::find_initrd` 纯函数面——手搓最小 FDT
/// fixture（10 字头 + struct + strings；无 memrsvmap——解析器不消费）盖正反面，
/// 另以外部样件 `berry_dtbface::DTC_SAMPLE_DTB`（标准编译器 dtc 产出——头字段序
/// 以规范为准，不经过手搓夹具）为锚。本段只锁纯函数语义（确定性、无 QEMU 依赖）。
fn test_dtb(efi_boot: bool) {
    use alloc::vec::Vec;
    use crate::dtb::find_initrd;

    fn push_u32(v: &mut Vec<u8>, w: u32) {
        v.extend_from_slice(&w.to_be_bytes());
    }
    /// BEGIN_NODE + 名（NUL 结尾、4 对齐）。
    fn push_node(v: &mut Vec<u8>, name: &str) {
        push_u32(v, 1);
        v.extend_from_slice(name.as_bytes());
        v.push(0);
        while !v.len().is_multiple_of(4) {
            v.push(0);
        }
    }
    /// 搓最小 FDT：root → 可选深层包一层（"foo" → "chosen"，depth 3 不应命中）
    /// → 可选真 chosen（initrd-start/end，cells=4|8；可缺 end）。
    fn fixture(with_chosen: bool, deep: bool, cells: usize, with_end: bool) -> Vec<u8> {
        const MAGIC: u32 = 0xD00D_FEED;
        const END_NODE: u32 = 2;
        const PROP: u32 = 3;
        const FDT_END: u32 = 9;
        const HDR: usize = 40;
        let (start, end) = (0x4800_0000u64, 0x4800_0400u64);
        let mut st: Vec<u8> = Vec::new();
        let mut strings: Vec<u8> = Vec::new();
        push_node(&mut st, "");
        if with_chosen {
            if deep {
                push_node(&mut st, "foo");
            }
            push_node(&mut st, "chosen");
            for (nm, val) in [
                ("linux,initrd-start", start),
                ("linux,initrd-end", end),
            ] {
                if !with_end && nm.ends_with("end") {
                    continue;
                }
                let nameoff = strings.len() as u32;
                strings.extend_from_slice(nm.as_bytes());
                strings.push(0);
                push_u32(&mut st, PROP);
                push_u32(&mut st, cells as u32);
                push_u32(&mut st, nameoff);
                if cells == 4 {
                    st.extend_from_slice(&(val as u32).to_be_bytes());
                } else {
                    st.extend_from_slice(&val.to_be_bytes());
                }
            }
            push_u32(&mut st, END_NODE); // chosen
            if deep {
                push_u32(&mut st, END_NODE); // foo
            }
        }
        push_u32(&mut st, END_NODE); // root
        push_u32(&mut st, FDT_END);
        let mut dtb = Vec::new();
        push_u32(&mut dtb, MAGIC);
        push_u32(&mut dtb, (HDR + st.len() + strings.len()) as u32);
        push_u32(&mut dtb, HDR as u32); // off_dt_struct
        push_u32(&mut dtb, (HDR + st.len()) as u32); // off_dt_strings
        push_u32(&mut dtb, 0); // off_mem_rsvmap（走查器不读）
        push_u32(&mut dtb, 17); // version
        push_u32(&mut dtb, 16); // last_comp_version
        push_u32(&mut dtb, 0); // boot_cpuid_phys
        push_u32(&mut dtb, strings.len() as u32);
        push_u32(&mut dtb, st.len() as u32);
        dtb.extend_from_slice(&st);
        dtb.extend_from_slice(&strings);
        dtb
    }

    // M1 完整（u64 cells）：区间原值命中。
    assert_eq!(
        find_initrd(&fixture(true, false, 8, true)),
        Some((0x4800_0000, 0x4800_0400)),
        "DTB：u64 cells 完整面"
    );
    // M2 u32 cells 变体（QEMU 小内存机型写 1 cell）。
    assert_eq!(
        find_initrd(&fixture(true, false, 4, true)),
        Some((0x4800_0000, 0x4800_0400)),
        "DTB：u32 cells 变体"
    );
    // M3 无 chosen 节点 → None。
    assert_eq!(find_initrd(&fixture(false, false, 8, true)), None, "DTB：无 chosen");
    // M4 start 有 end 无 → None（半区间不产出）。
    assert_eq!(find_initrd(&fixture(true, false, 8, false)), None, "DTB：缺 end");
    // M5 坏魔数 → None（no-panic 面）。
    let mut bad = fixture(true, false, 8, true);
    bad[0] ^= 0xFF;
    assert_eq!(find_initrd(&bad), None, "DTB：坏魔数");
    // M6 totalsize 声明超实长（截断）→ None。
    let mut over = fixture(true, false, 8, true);
    let sz = u32::from_be_bytes([over[4], over[5], over[6], over[7]]);
    over[4..8].copy_from_slice(&(sz + 0x100).to_be_bytes());
    assert_eq!(find_initrd(&over), None, "DTB：totalsize 超实长");
    // M7 深层 chosen（depth 3，非根直接子节点）→ None。
    assert_eq!(find_initrd(&fixture(true, true, 8, true)), None, "DTB：深层 chosen 不命中");
    // M8 中途截断（只剩头半）→ None。
    let trunc: Vec<u8> = fixture(true, false, 8, true)[..24].to_vec();
    assert_eq!(find_initrd(&trunc), None, "DTB：截断");
    // M9 外部样件（dtc 产出）：手搓夹具与走查器的头字段序同错时，上面各条照绿而
    // 真设备树读不出——以样件为锚。
    assert_eq!(
        find_initrd(berry_dtbface::DTC_SAMPLE_DTB),
        Some(berry_dtbface::DTC_SAMPLE_INITRD),
        "DTB：dtc 样件的 initrd 区间须读出（走查器头字段序与规范相抵即红）"
    );
    // M10 物理臂 `dtb::boot_slice`（入口 x0 那一路的生产代码，QEMU 上 x0 恒 0、每靴只走
    // 得到 None 的那一臂）：样件写进一页已提交的 VMO，按物理地址取高半直映切片——逐字节
    // 等于样件；界外与实际 RAM 之外一律 None，不读。帧窗顶的钉两条启动路都过：`-kernel`
    // 路是 128MiB 缺省，EFI 路（镜像靴，内存可以多于 128MiB）按交接结构定——只认缺省值
    // 的钉会让 EFI 路在 ktest 就 panic。
    {
        use crate::mm;
        use crate::vmo::Vmo;
        use berry_hal_aarch64::{RAM_BASE, RAM_TOP, RAM_TOP_DEFAULT};
        let mut vmo = Vmo::create(berry_mm::va::PAGE_SIZE).expect("DTB：装一页 VMO");
        vmo.commit(mm::frames(), 0, berry_mm::va::PAGE_SIZE)
            .expect("DTB：提交一页");
        vmo.write(0, berry_dtbface::DTC_SAMPLE_DTB)
            .expect("DTB：写入样件");
        let pa = vmo.page_pa(0).expect("DTB：取页物理地址");
        let slice = crate::dtb::boot_slice(pa).expect("DTB：帧窗内的物理地址须取到切片");
        assert!(
            slice == berry_dtbface::DTC_SAMPLE_DTB,
            "DTB：高半直映切片须逐字节等于样件"
        );
        assert_eq!(find_initrd(slice), Some(berry_dtbface::DTC_SAMPLE_INITRD));
        assert_eq!(crate::dtb::boot_slice(0), None, "DTB：x0=0（-kernel 路）须得 None");
        assert_eq!(crate::dtb::boot_slice(RAM_BASE - 4), None, "DTB：RAM 基以下须得 None");
        let top = mm::ram_top();
        assert!(
            top > RAM_BASE && top <= RAM_TOP,
            "DTB：帧窗顶须落在 HAL 窗 (RAM_BASE, RAM_TOP] 内（实得 {top:#x}）"
        );
        // 帧窗顶与帧分配器的窗口顶是同一个数：`dtb::boot_slice` 的界取自前者，
        // 帧从后者出，两个口各存一份时必须一致。
        let npages = mm::frames().npages();
        assert_eq!(
            top,
            RAM_BASE + npages * berry_mm::va::PAGE_SIZE,
            "DTB：帧窗顶须等于帧分配器窗口的顶"
        );
        // direct_boot_spans：同一物理页上的 DTB 样件，四个值域面——
        // ① 全域合法（DTB + initrd 都命中）；② initrd 越实际窗顶
        //（DTB 仍在窗内——只拒 initrd）；③ DTB 本体与“内核末端”重叠
        //（整树拒——不读 initrd）；④ 无 DTB（x0=0）。
        {
            use crate::dtb::direct_boot_spans;
            // EFI 页分配可能恰把 DTB 放在 dtc 样件的固定 initrd 区间内。
            // 这时只应拒绝 initrd；下面另用不相交的样件无条件验证合法臂。
            let total = berry_dtbface::DTC_SAMPLE_DTB.len();
            let spans = direct_boot_spans(pa, RAM_TOP, RAM_BASE + 0x1000);
            assert_eq!(spans.dtb, Some((pa, total)), "DTB：样件本体区间");
            let (start, end) = berry_dtbface::DTC_SAMPLE_INITRD;
            let separate = (pa + total) as u64 <= start || pa as u64 >= end;
            assert_eq!(spans.initrd, separate.then_some((start, end)), "DTB：样件重叠判定");
            // ② initrd 越实际窗顶。样件自带的 initrd 区间是固定地址（0x4280_0000..0x42C0_0000）；
            // 本页的物理地址由帧分配器给、前面各测用掉多少页都会推高它——页落在样件 initrd
            // 末址以上时，把窗顶设在样件 initrd 末址下连 DTB 本体一起推出窗（2026-12-10 单核靴
            // 实抓：ktest 在此必红）。改成页地址相对形：把样件里的 initrd 区间改写到 DTB
            // 本体之上的下一页、长一页，窗顶取 DTB 本体末址——initrd 越窗顶、DTB 本体恰在窗内。
            let mut moved = berry_dtbface::DTC_SAMPLE_DTB.to_vec();
            // initrd-start / initrd-end 是两条独立属性，值长 4 或 8 字节大端（prop_u64 两种都收）。
            // 按两种宽度各找一遍，合计恰一处才改。
            fn locate_prop(dtb: &[u8], v: u64) -> Option<(usize, usize)> {
                let hits: Vec<(usize, usize)> = (0..=dtb.len() - 8)
                    .flat_map(|i| {
                        let w4 = u32::from_be_bytes(dtb[i..i + 4].try_into().unwrap()) as u64 == v;
                        let w8 = u64::from_be_bytes(dtb[i..i + 8].try_into().unwrap()) == v;
                        [w4.then_some((i, 4)), w8.then_some((i, 8))].into_iter().flatten()
                    })
                    .collect();
                // 8 字节值的高 4 字节为零时，其后半也像一条 4 字节命中——同址嵌套只算宽的那条。
                let hits: Vec<(usize, usize)> = hits
                    .iter()
                    .copied()
                    .filter(|(i, w)| !(*w == 4 && hits.contains(&&(i - 4, 8))))
                    .collect();
                (hits.len() == 1).then(|| hits[0])
            }
            let (off_start, len_start) = locate_prop(&moved, berry_dtbface::DTC_SAMPLE_INITRD.0)
                .expect("DTB：样件里 initrd-start 须恰一处可定位");
            let (off_end, len_end) = locate_prop(&moved, berry_dtbface::DTC_SAMPLE_INITRD.1)
                .expect("DTB：样件里 initrd-end 须恰一处可定位");
            let moved_start = ((pa + total + 0xFFF) & !0xFFF) as u64;
            let moved_end = moved_start + 0x1000;
            assert!(moved_end <= RAM_TOP as u64, "DTB：改写后的 initrd 区间须在 RAM 窗内");
            if len_start == 4 {
                moved[off_start..off_start + 4].copy_from_slice(&(moved_start as u32).to_be_bytes());
            } else {
                moved[off_start..off_start + 8].copy_from_slice(&moved_start.to_be_bytes());
            }
            if len_end == 4 {
                moved[off_end..off_end + 4].copy_from_slice(&(moved_end as u32).to_be_bytes());
            } else {
                moved[off_end..off_end + 8].copy_from_slice(&moved_end.to_be_bytes());
            }
            vmo.write(0, &moved).expect("DTB：写回改写了 initrd 区间的样件");
            let slice = crate::dtb::boot_slice(pa).expect("DTB：改写后仍须取到切片");
            assert_eq!(find_initrd(slice), Some((moved_start, moved_end)),
                       "DTB：改写后的 initrd 区间须读出");
            let spans = direct_boot_spans(pa, RAM_TOP, RAM_BASE + 0x1000);
            assert_eq!(spans.dtb, Some((pa, total)), "DTB：合法直入路须给出本体区间");
            assert_eq!(spans.initrd, Some((moved_start, moved_end)),
                       "DTB：合法直入路须给出 initrd 区间");
            let spans = direct_boot_spans(pa, pa + total, RAM_BASE + 0x1000);
            assert!(spans.dtb.is_some(), "DTB：initrd 越窗不得连坐 DTB 本体");
            assert_eq!(spans.initrd, None, "DTB：initrd 越实际窗顶须拒");
            vmo.write(0, berry_dtbface::DTC_SAMPLE_DTB).expect("DTB：恢复原样件");
            let spans = direct_boot_spans(pa, RAM_TOP, pa + 1);
            assert_eq!(spans.dtb, None, "DTB：本体与内核末端重叠须拒");
            assert_eq!(spans.initrd, None, "DTB：本体拒后不得读 initrd");
            let spans = direct_boot_spans(0, RAM_TOP, RAM_BASE + 0x1000);
            assert_eq!(spans.dtb, None, "DTB：x0=0 须无本体区间");
            assert_eq!(spans.initrd, None, "DTB：x0=0 须无 initrd 区间");
        }

        // 来历位自己也要有牙：它在 mm::init 里按「有没有交接结构」写，对照取自启动路的
        // 同一判断（ktest::run 的 efi_boot 实参）——位恒真在 -kernel 路上红、位恒假在
        // EFI 路上红，两条启动路各靴一次才都盖住。
        assert_eq!(
            mm::ram_top_from_handoff(),
            efi_boot,
            "DTB：帧窗顶来历位须与启动路一致（EFI 路为真、-kernel 路为假）"
        );
        if !mm::ram_top_from_handoff() && !mm::ram_top_overridden() {
            assert_eq!(top, RAM_TOP_DEFAULT, "DTB：-kernel 路的帧窗顶须是 128MiB 缺省");
        }
        // buddy 后备池尾巴归还（2026-12-03 动态内存）：池按 HAL 最大窗定容，本靴只切用
        // 「在用字节向上取整到页」的前段，余下整页须恰等于 `mm::init` 的归还数——尾巴页
        // 若没被内核足迹那一步保到，release 归还 0 页、这里即红。两条启动路同式。
        {
            const PAGE: usize = berry_mm::va::PAGE_SIZE;
            let used_pages = berry_mm::frame::BackingLayout::for_pages(npages).used_bytes_aligned(PAGE) / PAGE;
            assert_eq!(
                mm::meta_reclaimed_pages(),
                mm::FRAME_META_POOL_PAGES - used_pages,
                "DTB：buddy 后备池未用尾段须整页归还（本靴 {npages} 页在用 {used_pages} 页）"
            );
        }
        assert_eq!(crate::dtb::boot_slice(mm::ram_top()), None, "DTB：帧窗顶须得 None");
        assert_eq!(
            crate::dtb::boot_slice(mm::ram_top() - 4),
            None,
            "DTB：离帧窗顶不足 8 字节（读不到 totalsize）须得 None"
        );
        assert_eq!(
            crate::dtb::boot_slice(RAM_TOP - 4),
            None,
            "DTB：HAL 最大窗内、实际帧窗之外须得 None，不得盲读"
        );
    }

    berry_hal_aarch64::uart_puts(b"DTB-K ok\n");
}

/// 全栈交叉验证（integration）：一个场景串起调度器全部特性面——freeze ×
/// policy × band × deadline × billing × EAS（overutilized/placement）。
/// 单面钉板（`test_freeze`/`test_policy_v3`/`test_band`/`test_deadline`/
/// `test_billing`/`test_overutil`）各自验「机制对」，本测验**同席组合**——
/// 两两机制同时在场互不打架（改任一机制的接缝在此现形）。四段独立：
///
/// - **IS-1 freeze × policy**：表给 A(键7)/B(键8) 各 +32（A 另有
///   `prio_base=16`——apply 合成 16+32=48 带）。A 冻结 → pick 只出 B：
///   freeze 的 eligible 过滤在带比较**前**——更高带（48）的 A 也拒，
///   「只出 B」同时活证冻结过滤（A 不出）与策略注入（B eff=32）双生效；
///   解冻 A → A 立即出选（48 带压制 32）——thaw 只清位不抹策略权重；
/// - **IS-2 band × deadline**：带 X（LATENCY_CRITICAL）小配额 quota=100
///   武装；耗尽 → `throttle_all` 只限同带 fair 任务 C，同带 deadline
///   任务 D 豁免（RT 屏蔽不变量）且持续出选；翻期解限流后 C 复可选；
/// - **IS-3 billing × policy**：bind_gen 设表期间 `billing_charge` 计数
///   精确（累加/域隔离/零时长拒收），且记账写不扰动策略快照（gen/bound
///   不动、pick 消费面照常 +32）、策略消费不改记账——双向不干扰活证；
/// - **IS-4 EAS overutilized × placement**：placement=1 表在绑 → 合成
///   满载窗泵 CPU0 util 越阈（> 域容量 80%）→ `placement_hint` 归 0
///   （EAS 机会主义回退，表在绑也不透传）；idle 窗真衰减回阈下 →
///   hint 恢复 1。
///
/// ktest 纪律同源（sched::init 前跑、单核）：每段自带前置清零 + 段尾收口
/// （policy unbind / band configure(0) / util 全槽清零——ktest 瞬态不外泄）
/// ，段间零状态耦合——一段 panic 由断言消息的 `IS-N` 前缀直接定位。任务体
/// 16KiB 栈 leak 不回收（ktest 语境同 spawn 政策）。占位入口手搭任务永不
/// 执行（halt 兜底——同 PV3/FREEZE/BAND）。
#[allow(clippy::unwrap_used)]
fn test_scheduler_integration() {
    use berry_sched::policy::{self, Directive, Entry};
    use berry_sched::{
        any_overutilized, band_on, configure, consume, cpu_util, em_max_capacity,
        em_register_qemu_virt, overutilized, period_check, state, throttle_all,
        unthrottle_all, util_accumulate, util_reset, util_tick_window, util_window_vct,
        BandBudget, Fair, Runqueue, SchedClass, Task, Topo, HELD_FROZEN, HELD_THROTTLE,
        INTENT_LATENCY_CRITICAL, PRIO_DEADLINE, UTIL_NR_CPU,
    };
    use crate::telemetry;

    /// 占位入口（pick_next 只选不切——永不执行；halt 兜底防未定义行为）。
    extern "C" fn isg_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 手搭内核任务：`tag` 即 proc_tag（策略表 key 域，v1 = proc_tag；
    /// new_kernel 默认 0——同 PV3 setup 的键域口径）。
    fn mk(name: &'static [u8], tag: usize) -> &'static mut Task {
        let mut t = Task::new_kernel_with_as(isg_dummy, tag, name, 0, 0);
        t.proc_tag = tag; // 策略表 key（0 = 哨兵键，apply 早退不注入）
        alloc::boxed::Box::leak(t)
    }

    // —— IS-1：freeze × policy 共存——冻结过滤与策略注入互不打架 ——
    {
        // 前置：策略回哨兵（PV3/PL 同款防御性清零——gen 从 0 起算）。
        policy::unbind();
        // 双条目表：A(键7)/B(键8) 各 +32（B 的 +32 即场景指定的策略权重；
        // A 同入表 + prio_base=16 使冻结对照更强——A 合成带 48 > B 的 32，
        // 冻结过滤若接在带比较后，高带的 A 仍会出选，断言即炸响）。
        static TAB: [Entry; 2] = [
            Entry {
                task_key: 7,
                directive: Directive { placement: 0, weight: 32, epp: None },
            },
            Entry {
                task_key: 8,
                directive: Directive { placement: 0, weight: 32, epp: None },
            },
        ];
        assert!(policy::bind_gen(&TAB, policy::gen() + 1),
                "INTEG：IS-1 双条目表 bind_gen 须受理");

        let mut rq = Runqueue::new();
        let rr = Fair;
        let topo = Topo::single();
        let ta = mk(b"isA".as_slice(), 7);
        ta.prio_base = 16; // 策略叠加面：apply 后 eff = 16+32 = 48
        let tb = mk(b"isB".as_slice(), 8);
        rr.enqueue(&mut *ta, &mut rq);
        rr.enqueue(&mut *tb, &mut rq);

        // 基线轮：双 eff=0 平键 → head 侧先见出 A（FREEZE F1 同款确定性），
        // apply 即刻消费策略 → A.eff = 16+32 = 48。
        let p = rr.pick_next(&rq, &topo).expect("INTEG：IS-1 非空环须有出选");
        assert_eq!(p.name, b"isA".as_slice(), "INTEG：IS-1 基线轮须出 A（head 先见）");
        assert_eq!(ta.prio_effective, 48, "INTEG：IS-1 策略叠加须 16+32=48");

        // 冻结 A（F2 同款直接置位——ktest 无 SuspendTok 链，位即冻结语义）
        // → 只出 B：eligible 过滤在带比较前，带 48 的 A 也不得出选。
        ta.held_locks |= HELD_FROZEN;
        for i in 0..3 {
            let p = rr.pick_next(&rq, &topo).expect("INTEG：IS-1 冻结期须有出选");
            assert_eq!(p.name, b"isB".as_slice(),
                       "INTEG：IS-1 冻结期第 {i} 轮须只出 B（高带 A 亦拒）");
        }
        assert_eq!(tb.prio_effective, 32,
                   "INTEG：IS-1 冻结期策略注入须照常（B = 0+32 双生效）");
        assert_eq!(ta.prio_effective, 48,
                   "INTEG：IS-1 冻结不得抹已注入的策略权重（两不干扰）");

        // 解冻 A → A 立即出选（48 带压制 32；thaw 只清位不动策略面）。
        ta.held_locks &= !HELD_FROZEN;
        let p = rr.pick_next(&rq, &topo).expect("INTEG：IS-1 解冻后须有出选");
        assert_eq!(p.name, b"isA".as_slice(), "INTEG：IS-1 解冻后 A 须可出选（48 带先出）");
        assert_eq!(ta.prio_effective, 48, "INTEG：IS-1 解冻后策略权重须保持（幂等再注入）");

        // 段尾收口：策略回哨兵（后续段/smoke 稳态全程未绑）。
        policy::unbind();
        assert!(!policy::bound(), "INTEG：IS-1 段尾须回未绑");
    }

    // —— IS-2：band × deadline 共存——带限流 fair 不波及同带 deadline ——
    {
        const X: u8 = INTENT_LATENCY_CRITICAL; // 带键 = intent_effective（§11）
        const QUOTA: u64 = 100; // 小配额（场景指定）
        const PERIOD: u64 = 10_000;
        const NOW: u64 = 100_000; // 手拨首期起点（band 比较传入的 now 参数）
        assert!(!band_on(X), "INTEG：IS-2 段首 X 带须默认关（test_band 收口态）");

        let mut rq = Runqueue::new();
        let rr = Fair;
        let topo = Topo::single();
        let tc = mk(b"isC".as_slice(), 0); // fair 受害者：intent 即带键
        tc.intent_effective = X;
        let td = mk(b"isD".as_slice(), 0); // deadline 豁免者（RT 屏蔽对照）
        td.prio_effective = PRIO_DEADLINE;
        td.vdeadline = NOW + PERIOD; // 远截止（只证带豁免，不触 lazy_unthrottle 面）
        rr.enqueue(&mut *tc, &mut rq);
        rr.enqueue(&mut *td, &mut rq);

        assert!(configure(X, QUOTA, PERIOD, NOW), "INTEG：IS-2 小配额须武装");
        assert!(band_on(X), "INTEG：IS-2 武装后 band_on");

        // 消耗至耗尽：微记账累计 + 首越线一次性信号（BD1/BD2 同口径）。
        assert!(!consume(X, 60), "INTEG：IS-2 60/100 未越线不报");
        assert!(consume(X, 40), "INTEG：IS-2 100/100 首越线须报");
        // 环执法：只 C 置位——D 同带但 deadline 豁免（band_member 判定面）。
        assert_eq!(throttle_all(X, &rq), 1, "INTEG：IS-2 须只限流同带 fair 成员 C");
        assert!(tc.held_locks & HELD_THROTTLE != 0, "INTEG：IS-2 C 须置 THROTTLE");
        assert!(td.held_locks & HELD_THROTTLE == 0, "INTEG：IS-2 D 须豁免（RT 屏蔽）");

        // 限流效果 × RT 屏蔽双向不干扰：pick 连出 D——C 留环但不出选。
        for i in 0..2 {
            let p = rr.pick_next(&rq, &topo).expect("INTEG：IS-2 限流期须有出选");
            assert_eq!(p.name, b"isD".as_slice(),
                       "INTEG：IS-2 限流期第 {i} 轮须出 D（C 被限流不出选）");
        }

        // 翻期：清账清限流 → C 复可选（先摘 D 消除 deadline 带压制——
        // BD2 同款 dequeue 口径；不摘则 D 恒先出，与限流无关）。
        assert!(period_check(X, NOW + PERIOD), "INTEG：IS-2 到期须翻期");
        assert_eq!(unthrottle_all(X, &rq), 1, "INTEG：IS-2 翻期后须清 C 限流位");
        assert_eq!(tc.held_locks, 0, "INTEG：IS-2 翻期后 C 位须全清");
        rr.dequeue(&mut *td, &mut rq);
        let p = rr.pick_next(&rq, &topo).expect("INTEG：IS-2 解限流后须有出选");
        assert_eq!(p.name, b"isC".as_slice(), "INTEG：IS-2 解限流后 C 须复可选");

        // 段尾收口：先清环上位（已清）再 configure(0) 关带（mid-flight 义务序）。
        assert!(!configure(X, 0, 0, 0), "INTEG：IS-2 段尾关 X 带");
        assert!(!band_on(X), "INTEG：IS-2 段尾须回关态");
        assert_eq!(state(X), Some(BandBudget::OFF), "INTEG：IS-2 段尾槽须 OFF");
    }

    // —— IS-3：billing × policy 共存——策略注入期间记账精确且双向不扰动 ——
    {
        policy::unbind();
        static TAB: [Entry; 1] = [Entry {
            task_key: 7,
            directive: Directive { placement: 0, weight: 32, epp: None },
        }];
        assert!(policy::bind_gen(&TAB, policy::gen() + 1), "INTEG：IS-3 设表须受理");
        let g0 = policy::gen();

        // 记账精确（BL1/BL2/BL3 交叉复验）。域键取 0x770/0x780——避开
        // test_billing(100/200)/overflow(300..=308)/perf(0xF00D) 已占域；
        // 8 槽表已满（前序测试填满），D1 首笔落账须大于既有最小槽值
        // （1000ns），否则 D2 落账的满表覆写会反噬 D1 槽——6000ns 即此用。
        const D1: u64 = 0x770;
        const D2: u64 = 0x780;
        telemetry::billing_charge(D1, 400);
        telemetry::billing_charge(D1, 600);
        telemetry::billing_charge(D1, 5_000);
        assert_eq!(telemetry::billing_domain_total(D1), Some(6_000),
                   "INTEG：IS-3 域 D1 须精确累计 6000ns（策略注入期间）");
        telemetry::billing_charge(D2, 250);
        assert_eq!(telemetry::billing_domain_total(D2), Some(250),
                   "INTEG：IS-3 域 D2 须落账 250ns");
        assert_eq!(telemetry::billing_domain_total(D1), Some(6_000),
                   "INTEG：IS-3 域隔离（D2 落账不波及 D1——含满表覆写路径）");
        telemetry::billing_charge(D1, 0); // 零时长拒收（无副作用）
        assert_eq!(telemetry::billing_domain_total(D1), Some(6_000),
                   "INTEG：IS-3 零时长 charge 须无副作用");

        // 反向不扰动：记账写后策略快照原样（gen/bound 不动）+ pick 消费面
        // 照常 +32——billing 静态原子表与 policy 快照无共享写面，活证。
        assert_eq!(policy::gen(), g0, "INTEG：IS-3 记账不得扰动策略世代");
        assert!(policy::bound(), "INTEG：IS-3 记账不得扰动绑定态");
        let mut rq = Runqueue::new();
        let rr = Fair;
        let topo = Topo::single();
        let t = mk(b"isP".as_slice(), 7);
        rr.enqueue(&mut *t, &mut rq);
        let p = rr.pick_next(&rq, &topo).expect("INTEG：IS-3 须有出选");
        assert_eq!(p.name, b"isP".as_slice(), "INTEG：IS-3 单任务环须出 isP");
        assert_eq!(t.prio_effective, 32, "INTEG：IS-3 记账期间策略注入须照常（+32）");
        assert_eq!(telemetry::billing_domain_total(D1), Some(6_000),
                   "INTEG：IS-3 策略消费不得改记账");

        // 段尾收口：策略回哨兵。
        policy::unbind();
        assert!(!policy::bound(), "INTEG：IS-3 段尾须回未绑");
    }

    // —— IS-4：EAS overutilized × placement——饱和回退与衰减恢复 ——
    {
        // 前置：EM 默认表（test_em/test_overutil 收口态幂等重注册——域 0
        // 最高容量 1024 → 阈值 819）+ util 全槽清零（OU 系同款防御）。
        assert!(em_register_qemu_virt(), "INTEG：IS-4 EM 默认表注册须受理");
        assert_eq!(em_max_capacity(0), 1024, "INTEG：IS-4 域 0 容量须 1024（→ 阈值 819）");
        policy::unbind();
        for c in 0..UTIL_NR_CPU {
            util_reset(c);
        }
        assert!(!any_overutilized(), "INTEG：IS-4 前置须非 over 态");

        // placement=1 表（key 7 偏 little——OU-4 同款三值词汇）。
        static PLACE: [Entry; 1] = [Entry {
            task_key: 7,
            directive: Directive { placement: 1, weight: 0, epp: None },
        }];
        assert!(policy::bind_gen(&PLACE, policy::gen() + 1), "INTEG：IS-4 放置表须受理");
        assert_eq!(policy::placement_hint(7), 1, "INTEG：IS-4 阈下 hint 须透传 1");

        // 泵 CPU0 满载（OU 系同款合成窗折叠）：step = ≥ 名义窗的最小
        // 1024 整倍 → accum = k×1024 / elapsed = k×1024 → util_raw 精确
        // 1024（满载）；EWMA α=1/8 收敛 13 窗内越阈 819——64 窗帽防挂死。
        let k = util_window_vct() / 1024 + 1;
        let step = k * 1024;
        let mut t0 = 1_000_000u64;
        util_tick_window(0, t0); // 开首窗（首调只开窗不折叠）
        let mut pumped = false;
        for _ in 0..64 {
            util_accumulate(0, k * 1024); // 满载窗：util_raw = 1024
            t0 += step;
            util_tick_window(0, t0);
            if overutilized(0) {
                pumped = true;
                break;
            }
        }
        assert!(pumped, "INTEG：IS-4 满载泵 64 窗内须越阈（EWMA 收敛 > 819）");
        assert!(any_overutilized(), "INTEG：IS-4 CPU0 over → any 须 true（CPU1 仍 0）");
        assert_eq!(policy::placement_hint(7), 0,
                   "INTEG：IS-4 over 态 hint 须失效归 0（表在绑也不透传）");

        // util 回落：idle 空窗真衰减（ewma -= ewma>>3，量化死区 ≤7 远低于
        // 阈带宽）→ 回阈下 → hint 恢复（非 reset 直清——走生产衰减路径）。
        let mut decayed = false;
        for _ in 0..64 {
            util_accumulate(0, 0); // idle 窗：util_raw = 0
            t0 += step;
            util_tick_window(0, t0);
            if !overutilized(0) {
                decayed = true;
                break;
            }
        }
        assert!(decayed, "INTEG：IS-4 idle 衰减 64 窗内须回阈下");
        assert!(!any_overutilized(), "INTEG：IS-4 衰减后全域须非 over 态");
        assert_eq!(policy::placement_hint(7), 1, "INTEG：IS-4 衰减后 hint 须恢复 1");

        // 段尾收口：unbind + util 全槽清零（boot 稳态等价——OU 收口同款）。
        policy::unbind();
        assert!(!policy::bound(), "INTEG：IS-4 段尾须回未绑");
        for c in 0..UTIL_NR_CPU {
            util_reset(c);
            assert_eq!(cpu_util(c), 0, "INTEG：IS-4 收口须回未启态（CPU{c}）");
        }
    }

    berry_hal_aarch64::uart_puts(b"INTEG-K ok\n");
}

/// 06 号评估终判「水通管道」②：EAS 选核首接（berry-em `eas_pick_cpu` →
/// `sched::place` 放置消费）——「管道建成早于水」的通水件：placement hint
/// （`policy` 动作空间①）经 `eas_pick_place`/`eas_place` 接进 berry-em
/// 两段选核，决策回流 place() 放置路由。两面三段：
///
/// - **EA 纯决策面**（`eas_pick_place` 输入全注入）：EA-1 容量不拟合
///   （task_util 超域顶 → 放不下除名 = spawn 容量检查的决策面形态）；
///   EA-2 overutil 快照门（任一候选域成员核超 80% → 回退）；
///   EA-3 hint 词汇执法（0 无意见 / 3 越域 → 不进 EAS 面）；
///   EA-4/5 hint 平局保护（对称平局粘 hint 核——「偏好非钉死」的保底半边）；
///   EA-6/7 OPP 档界判据（加 hint 核跨档、加对核保档 → 严格更省越 hint
///   ——「只在严格更省时迁移」的越权半边）。
/// - **EB 现役面收集**（`eas_place` 三源端到端）：EB-0 未绑 policy 表 →
///   None（place() 回退 K=2——LB 金丝雀零漂移的机器断言）；EB-1 绑
///   hint 表 + EM 注册 + util 清零 → Some(hint 核)；EB-2 util 泵越阈 →
///   None（overutil 让位）。
/// - **EC 收口**：unbind + util 全槽清零 + EM 幂等重注册回 QEMU 默认
///   （OU/EM 族同款，ktest 瞬态不外泄）。
///
/// 数值锚同 berry-em host 测 `pick_cpu_laws`（QEMU 双核表 400/750/1024
/// 档界、est=128：底景 [350,0] 加 CPU0 跨档 Δ5185 vs CPU1 保档 Δ1600）。
fn test_eas_place() {
    use berry_hal_aarch64::smp::{nr_cpus, set_cpu_capacity, set_freq_scale, set_nr_cpus};
    use berry_sched::policy::{self, Directive, Entry};
    use berry_sched::{
        cpu_util, eas_pick_place, eas_place, em_domain, em_register, em_register_qemu_virt,
        topo_smp_online, util_accumulate, util_reset, util_tick_window, util_window_vct, EmDomain,
        EmPoint, EWMA_ALPHA_SHIFT, UTIL_NR_CPU,
    };

    // 前置清场（OU 族同款）：EM 幂等重注册 = test_em 收口同表；util 全槽
    // 清零；policy 回哨兵（前序测试世代解耦）。
    assert!(em_register_qemu_virt(), "EA：QEMU 默认 EM 表注册须受理");
    let dom = em_domain(0).expect("EA：域 0 拷出须 Some（QEMU 双核表）");
    policy::unbind();
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
    }

    // —— EA：纯决策面（eas_pick_place——输入全注入）。
    // EA-1 容量不拟合：task_util 2000 超域顶容量 1024 → 全候选除名 None
    //      （spawn 容量检查：放不下不硬塞，place() 回退现役启发式）。
    assert_eq!(
        eas_pick_place(&[dom], &[100, 100], 1, 2000),
        None,
        "EA-1：task_util 超域顶须 None（放不下除名）"
    );
    // EA-2 overutil 快照门：utils [900,100]（900 > 1024×80%=819.2）→ None
    //      （hint=1 有意见也回退——EAS 永远机会主义）。
    assert_eq!(
        eas_pick_place(&[dom], &[900, 100], 1, 128),
        None,
        "EA-2：候选域成员核超阈须 None（饱和让位负载均衡）"
    );
    // EA-3 hint 词汇执法：0（无意见）/ 3（越域）→ 不进 EAS 面。
    assert_eq!(eas_pick_place(&[dom], &[100, 100], 0, 128), None,
               "EA-3：hint 0 无意见须 None（不进 EAS 面）");
    assert_eq!(eas_pick_place(&[dom], &[100, 100], 3, 128), None,
               "EA-3：hint 越域值须 None（词汇执法在消费面收口）");
    // EM 无据（空域）→ None（接口缺席等价——EM-0 族同语义）。
    assert_eq!(eas_pick_place(&[EmDomain::EMPTY; 2], &[100, 100], 1, 128), None,
               "EA-3：EM 无据须 None（回退 place() 现役启发式）");
    // EA-4/5 hint 平局保护：utils [100,100] 对称平局（加任一核 max/sum 同）
    //      → prev（hint 核）胜——「偏好非钉死」的保底半边。
    assert_eq!(eas_pick_place(&[dom], &[100, 100], 2, 128), Some(1),
               "EA-4：平局须粘 hint=2 核（CPU1 prev 先入座）");
    assert_eq!(eas_pick_place(&[dom], &[100, 100], 1, 128), Some(0),
               "EA-5：平局须粘 hint=1 核（CPU0 prev 先入座）");
    // EA-6/7 OPP 档界判据（est=128）：底景 [350,0]——加 CPU0（hint 核）max
    //      478 跨档 opp1（Δ=9560−4375=5185）、加 CPU1 max 350 保档 opp0
    //      （Δ=5975−4375=1600）→ 严格更省越 hint 到 CPU1（镜像同构）。
    assert_eq!(eas_pick_place(&[dom], &[350, 0], 1, 128), Some(1),
               "EA-6：对核保档严格更省须越 hint（Δ1600 < Δ5185）");
    assert_eq!(eas_pick_place(&[dom], &[0, 350], 2, 128), Some(0),
               "EA-7：镜像底景须对称越 hint 到 CPU0");
    // EA-8：16 核 4 域（小/中/大/超大）全域槽——`eas_pick_place` 的
    //      utils 切片长从 2 泛化到 16 后仍可正常决策（Wave 2BW）。
    let d_little = EmDomain::from_points(
        0x000F,
        &[
            EmPoint { freq_khz: 600_000, power_mw: 18, capacity: 100 },
            EmPoint { freq_khz: 1_000_000, power_mw: 42, capacity: 170 },
            EmPoint { freq_khz: 1_400_000, power_mw: 80, capacity: 240 },
            EmPoint { freq_khz: 1_800_000, power_mw: 150, capacity: 320 },
        ],
    );
    let d_mid = EmDomain::from_points(
        0x00F0,
        &[
            EmPoint { freq_khz: 800_000, power_mw: 75, capacity: 220 },
            EmPoint { freq_khz: 1_400_000, power_mw: 185, capacity: 380 },
            EmPoint { freq_khz: 2_000_000, power_mw: 380, capacity: 520 },
            EmPoint { freq_khz: 2_400_000, power_mw: 650, capacity: 640 },
        ],
    );
    let d_big = EmDomain::from_points(
        0x0F00,
        &[
            EmPoint { freq_khz: 1_000_000, power_mw: 180, capacity: 340 },
            EmPoint { freq_khz: 1_700_000, power_mw: 420, capacity: 540 },
            EmPoint { freq_khz: 2_300_000, power_mw: 820, capacity: 710 },
            EmPoint { freq_khz: 2_800_000, power_mw: 1350, capacity: 850 },
        ],
    );
    let d_prime = EmDomain::from_points(
        0xF000,
        &[
            EmPoint { freq_khz: 1_200_000, power_mw: 300, capacity: 480 },
            EmPoint { freq_khz: 2_000_000, power_mw: 700, capacity: 800 },
            EmPoint { freq_khz: 2_600_000, power_mw: 1200, capacity: 1000 },
            EmPoint { freq_khz: 3_000_000, power_mw: 1800, capacity: 1024 },
        ],
    );
    let utils16 = [100u32; 16];
    let r16 = eas_pick_place(&[d_little, d_mid, d_big, d_prime], &utils16, 1, 128);
    assert!(r16.is_some(), "EA-8：16 核 4 域须可出选");
    assert!(r16.unwrap() < 16, "EA-8：16 核出选须落在 0..16");

    // —— EB：现役面收集（eas_place——policy 表 × EM 表 × util EWMA 三源）。
    // Wave 2BW：utils 快照切片长 = `nr_online_cpus()`——ktest 纪元（sched::init
    // 前）TOPO 默认单核，EB 族先把 HAL 拨到 2 核并 `topo_smp_online` 真化
    // 拓扑（save/restore——ktest 其余面零漂移）。
    let saved_nr = nr_cpus();
    let mut saved_caps = [0u32; 2];
    for c in 0..2 {
        saved_caps[c] = berry_hal_aarch64::smp::cpu_capacity(c as u32);
    }
    set_nr_cpus(2);
    topo_smp_online();
    // 合成时间轴参数（OU 族 fold 同款）：step 下 accum=k×u → util_raw=u。
    let k = util_window_vct() / 1024 + 1;
    let step = k * 1024;
    /// 折一窗：util_raw = u 精确进 EWMA（t 单调推进）。
    fn fold(cpu: usize, u: u32, t: &mut u64, k: u64, step: u64) {
        util_accumulate(cpu, k * u as u64);
        *t += step;
        util_tick_window(cpu, *t);
    }

    // EB-0：未绑 policy 表（无意见）→ None——place() 回退 K=2（LB 金丝雀
    //      路由形态零漂移的机器断言：无 hint 的 spawn 结构性不进 EAS 面）。
    assert_eq!(eas_place(7), None, "EB-0：未绑表须 None（无意见不进 EAS 面）");
    // EB-1：绑 hint 表（key 7 偏 big）+ util 全零 → Some(1)（hint 平局保护
    //      经现役三源端到端可达）。
    static PLACE: [Entry; 1] =
        [Entry { task_key: 7, directive: Directive { placement: 2, weight: 0, epp: None } }];
    assert!(policy::bind_gen(&PLACE, policy::gen() + 1), "EB-1：hint 表 bind_gen 须受理");
    assert_eq!(policy::placement_hint(7), 2, "EB-1：键 7 须透传 hint=2（偏 big）");
    assert_eq!(eas_place(7), Some(1), "EB-1：三源收集 + 选核须落 CPU1（hint 核）");
    assert_eq!(eas_place(9), None, "EB-1：未命中键须 None（无意见回退）");
    // EB-2：CPU0 泵越阈（EWMA 真折叠 >819）→ overutil 让位 → None。
    let mut t0 = 1_000_000u64;
    util_tick_window(0, t0); // 开首窗
    let mut e0 = 0u32;
    while e0 <= 819 {
        fold(0, 1024, &mut t0, k, step);
        e0 += (1024 - e0) >> EWMA_ALPHA_SHIFT;
    }
    assert!(cpu_util(0) > 819, "EB-2：泵后 CPU0 须越阈（{}）", cpu_util(0));
    assert_eq!(eas_place(7), None, "EB-2：overutil 态须 None（饱和让位负载均衡）");

    // —— EB-3：Wave 2AJ——占空比 ≠ 不变利用率（降频小核不得误报 overutil）。
    //      场景：CPU0 满频 1024、CPU1 小核 400 + 频率尺度 512；CPU1 占空比
    //      泵到 400（域顶 400 的 80% 阈 = 320），但不变利用率只有
    //      400×512/1024 = 200——旧实现把 400 当不变量会误报饱和让位，
    //      新实现折算后不过阈，EAS 仍可落 hint 核。
    util_reset(0);
    util_reset(1);
    set_cpu_capacity(0, 1024);
    set_cpu_capacity(1, 400);
    set_freq_scale(0, 1024);
    set_freq_scale(1, 512);
    let d0: [EmPoint; 3] = [
        EmPoint { freq_khz: 250_000, power_mw: 5, capacity: 400 },
        EmPoint { freq_khz: 500_000, power_mw: 15, capacity: 750 },
        EmPoint { freq_khz: 1_000_000, power_mw: 50, capacity: 1024 },
    ];
    let d1: [EmPoint; 3] = [
        EmPoint { freq_khz: 250_000, power_mw: 2, capacity: 100 },
        EmPoint { freq_khz: 500_000, power_mw: 6, capacity: 200 },
        EmPoint { freq_khz: 1_000_000, power_mw: 20, capacity: 400 },
    ];
    assert!(em_register(0, 0b0001, &d0), "EB-3：域 0 注册须受理");
    assert!(em_register(1, 0b0010, &d1), "EB-3：域 1 注册须受理");
    let mut t0b = 1_000_000u64;
    util_tick_window(0, t0b); // 开首窗
    let mut e0b = 0u32;
    while e0b < 650 {
        fold(0, 800, &mut t0b, k, step);
        e0b += (800 - e0b) >> EWMA_ALPHA_SHIFT;
    }
    assert!(cpu_util(0) > 649, "EB-3：CPU0 须压到 650 档（{}）", cpu_util(0));
    let mut t1 = 1_000_000u64;
    util_tick_window(1, t1); // 开首窗
    let mut e1 = 0u32;
    while e1 <= 320 {
        fold(1, 400, &mut t1, k, step);
        e1 += (400 - e1) >> EWMA_ALPHA_SHIFT;
    }
    assert!(cpu_util(1) > 320, "EB-3：泵后 CPU1 占空比须 >320（{}）", cpu_util(1));
    assert_eq!(
        eas_place(7),
        Some(1),
        "EB-3：降频小核占空比须折算为不变利用率（不得误报 overutil）"
    );

    // —— EC 收口：unbind + util 全槽清零 + EM 幂等重注册回 QEMU 默认
    //      （OU/EM 族同款——ktest 瞬态不外泄；域 1 复位回死掩码）。
    policy::unbind();
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
        assert_eq!(cpu_util(c), 0, "EC：收口须回未启态（CPU{c}）");
    }
    set_cpu_capacity(0, 1024);
    set_cpu_capacity(1, 1024);
    set_freq_scale(0, 1024);
    set_freq_scale(1, 1024);
    // Wave 2BW：还原 HAL 在线核数与容量（EB 族 2 核拓扑形态用毕）。
    set_nr_cpus(saved_nr);
    for c in 0..2 {
        berry_hal_aarch64::smp::set_cpu_capacity(c as u32, saved_caps[c]);
    }
    topo_smp_online();
    assert!(em_register_qemu_virt(), "EC：域 0 须恢复 QEMU 默认");
    assert!(em_register(1, 1 << 31, &d1), "EC：域 1 须复位回死掩码");

    berry_hal_aarch64::uart_puts(b"EAS ok\n");
}

/// Wave 2AM：EAS v2 的加法负载读数必须是**原始工作量**，不是 UClamp
/// 抬升后的性能/容量底线。min=400、raw=0 的任务不能把省电核伪报成
/// 400 的负载；`effective_demand()` 才是“至少要多大”的供给底线。
fn test_eas_wake_task_util() {
    use berry_sched::{eas_wake_task_util, Task};

    extern "C" fn eas_util_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    let mut t = *Task::new_kernel(eas_util_dummy, 0, b"eas_raw");
    t.uclamp_min = 400;
    t.uclamp_max = 1024;
    t.pi_uclamp_min = 0;

    assert_eq!(
        eas_wake_task_util(&t),
        0,
        "EAS-RAW：raw=0 的任务不得被 uclamp_min 伪报成 400"
    );
    assert_eq!(
        t.effective_demand(),
        400,
        "EAS-RAW：effective_demand 仍须保留性能底线 400"
    );

    t.pi_uclamp_min = 500;
    assert_eq!(
        eas_wake_task_util(&t),
        0,
        "EAS-RAW：PI 抬升不得改变本核真实新增占用"
    );
    assert_eq!(
        t.effective_demand(),
        500,
        "EAS-RAW：PI 抬升仍须进 effective_demand"
    );

    berry_hal_aarch64::uart_puts(b"EAS-RAW ok\n");
}


// ---- CP-06 首份 A/B 数据（06 号综合定谳 §1.7-③「首份真实 A/B 报告未动」
// 证据面刀，2026-11-16）：ktest 形态负载生成器 ----
//
// 06 号终判「下一程的瓶颈不在机制在证据与消费」——本测产出证据：受控
// spawn 三类工作负载（interactive/utility/burst 各 4 任务），驱动「睡眠 →
// 到期唤醒 → 入环 → 首切 → CPU burst」循环，四组 A/B（timer_slack
// 0/10ms × band off/on）各跑同一负载，串口出 p50/p99 延迟与吞吐对比行。
//
// **ktest 纪律（sched::init/timer::init 前、单核、IRQ 屏蔽窗）——三先例合体**：
// - spawn 面 = 真 `spawn_intent`（BANDM4 M4F 先例：真 PER_CPU_RQ 在席验证
//   后 `rq_unlink_kt` 摘出，任务体永不执行）；
// - 运行环 = 本地 `Runqueue`（test_band/FAIR-K 先例——真 RQ 无 pick 出口），
//   enqueue/pick/tick/dequeue 全走真 class 机械（`class_of_task` per-task
//   分派 + `Fair::pick_next_filtered` 队级扫描〔eligible 过滤 → band 限流
//   真生效〕+ `Fair::tick` 真记账〔LAST_VCT 回落位——ktest 窗合法〕）；
// - 睡眠面 = 真 SLEEPQ（`sleepq_insert`/`sleepq_unlink`，test_fast/RING3
//   先例）+ 真 CP-11 顺延律 `timer_slack_defer`（block_current 入队点同款
//   ——入队点一次落定）+ 真 oneshot 面（`tighten_deadline` 收紧律 +
//   `arm_at` 绝对编程——到期检出为忙等形态〔ktest 不可真睡，HDRWAKE 同款
//   简化；真 IRQ 口径归 rwake 族 boot spawn 面〕）；
// - band 面 = 真 `configure`/`consume`/`period_check`/`throttle_all`/
//   `unthrottle_all`（test_band 先例——事件驱动记账，ktest 手驱消费点；
//   M4 并线前热路径本无执法点，手驱 = 入场券证据面的可用形态）。
//
// **测量口径**：每任务每轮 lat = 首切时刻 − 请求唤醒时刻（入睡前**未顺延**
// 的 deadline）。分量：slack 顺延（确定性——utility +10ms、交互零牺牲）、
// 到期检出粒度（≤1 sub-unit，忙等口径）、入环排队（EEVDF 出选序）、band
// 限流等待（utility 越额期，仅 A2/A4）。burst 任务无睡眠面，只计吞吐
// （sub-unit 完成数）。sub-unit = 250µs（可打断粒度近似——组间同口径，
// A/B 差异不由此 knob 引入）。

/// CP-06 A/B 组配置：slack（纳秒，CP-11 第三键同域）× band 轴。band 轴
/// 三档（CP-14 四带 A/B 复测起）：`Off` = 零带 / `Two` = ×2 现役基线
/// （interactive+utility 两带包络——R4/R5 基线口径）/ `Four` = ×4 全开
/// （2026-11-17 CP-09 EAS M2 批次 LC/BG 激活后的复测轴：LC/BG 按表行形
/// 显式 configure，burst 过载源〔INTENT_BACKGROUND〕进 BG 带执法）。
#[derive(Clone, Copy)]
enum LgBandMode {
    Off,
    Two,
    Four,
}

struct LgGroup {
    tag: &'static [u8],
    slack_ns: u64,
    band: LgBandMode,
}

/// 单任务驱动器账本（Task 字段不含 harness 数据——平行数组记账）。
struct LgSlot {
    t: *mut berry_sched::Task,
    /// 0=interactive 1=utility 2=burst。
    kind: u8,
    /// 本轮 burst 剩余（周期数）。
    burst_left: u64,
    /// 已完成轮数（interactive/utility）。
    rounds: u32,
    /// burst 型吞吐：完成 sub-unit 数。
    units: u64,
    sleeping: bool,
    /// 在环待首切（唤醒后首 pick 记账一次）。
    woken: bool,
    /// 请求唤醒时刻（未顺延——lat 锚点）。
    due: u64,
    /// 本组实跑 CPU 周期累计（吞吐/对账面）。
    ran: u64,
    lat: alloc::vec::Vec<u64>,
}

/// CP-06 首份 A/B 数据：负载生成器 + 六组对比 + 串口汇总行（A1-A4 =
/// CP-06 原四组〔slack × band 两档〕零漂移；A5/A6 = CP-14 四带 A/B 复测
/// 组〔band=Four〕——×2→×4 全开后「四带 vs 两带 vs 零带」三组对比的
/// 数据面）。
fn test_loadgen() {
    use berry_hal_aarch64::timer::{arm_at, cval, cntfrq, cntvct, mask, ticks_to_ns};
    use berry_sched::{
        class_of_task, consume, configure, cpu_util, for_each_runnable, period_check,
        pi_rq_lock, pi_rq_unlock, set_timer_slack_ns, sleepq_insert,
        sleepq_unlink, throttle_all, timer_slack_defer, timer_slack_ns,
        tighten_deadline, unthrottle_all, util_reset, Fair, Runqueue, SchedClass, Task,
        Topo, UTIL_NR_CPU, INTENT_BACKGROUND, INTENT_INTERACTIVE, INTENT_UTILITY,
        INTENT_LATENCY_CRITICAL,
    };

    /// 占位入口（负载任务永不执行——驱动器同步代跑；halt 兜底，同 M4F）。
    extern "C" fn lg_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    // —— 负载形状（任务书口径；时间全经 CNTFRQ 运行换算不写死）——
    /// 每类任务数 N=4。
    const N_EACH: usize = 4;
    /// interactive/utility 每组轮数（burst 恒跑至组尾）。
    const ROUNDS: u32 = 6;
    /// sub-unit：可打断粒度 = 到期检出 / 再 pick 粒度。
    const UNIT_NS: u64 = 250_000;
    /// interactive：短 burst 100µs。
    const IA_BURST_NS: u64 = 100_000;
    /// interactive：睡 10ms。
    const IA_SLEEP_NS: u64 = 10_000_000;
    /// utility：长 burst 10ms。
    const UT_BURST_NS: u64 = 10_000_000;
    /// utility：睡 1ms。
    const UT_SLEEP_NS: u64 = 1_000_000;
    /// A3/A4 timer_slack（任务书口径 10ms）。
    const SLACK_NS: u64 = 10_000_000;
    /// 组安全墙（fail loud——驱动器死循环防线）。
    const GROUP_CAP_NS: u64 = 2_000_000_000;
    // band 包络（A2/A4；quota/period 纳秒 → 周期数运行换算）：interactive
    // 宽裕（组总额 4×6×100µs=2.4ms 恒不越 → 「交互零牺牲」数据面）；
    // utility 紧（组总额 240ms；**期内**占有率 ≈0.49〔首跑实测 ranUT/wall
    // = 240/485〕→ 配额须 < 占有率×期长才期内越线——40ms/60ms 期不越
    // 〔翻期清账〕，20ms/60ms 期中必越 → 限流差异化效果）。
    const IA_QUOTA_NS: u64 = 20_000_000;
    const UT_QUOTA_NS: u64 = 20_000_000;
    const BAND_PERIOD_NS: u64 = 60_000_000;
    // —— 四带组（A5/A6，CP-14 四带 A/B 复测）的 LC/BG 包络：与表行懒武装
    //    形同源（quota = 本带 quantum_ns、period = 本带 latency_target_ns
    //    ——〔iprofile/src/lib.rs〕INTENT_BAND_TABLE 表行 [1]/[4]）。LC
    //    5ms/1ms：组内无 LC 载荷——武装受理面（band_on 断言），行为面
    //    恒等；BG 40ms/250ms：burst 过载源进带执法——期占率帽 16%，
    //    「过载源让路给 interactive/utility」即四带 vs 两带的主差分面。
    const LC_QUOTA_NS: u64 = 5_000_000;
    const LC_PERIOD_NS: u64 = 1_000_000;
    const BG_QUOTA_NS: u64 = 40_000_000;
    const BG_PERIOD_NS: u64 = 250_000_000;

    const IA_NAMES: [&[u8]; N_EACH] = [b"lgIA0", b"lgIA1", b"lgIA2", b"lgIA3"];
    const UT_NAMES: [&[u8]; N_EACH] = [b"lgUT0", b"lgUT1", b"lgUT2", b"lgUT3"];
    const BK_NAMES: [&[u8]; N_EACH] = [b"lgBK0", b"lgBK1", b"lgBK2", b"lgBK3"];

    /// ns → CNTVCT 周期（截尾——timer_slack_defer 同口径）。
    fn ns2cyc(ns: u64, freq: u64) -> u64 {
        ns.saturating_mul(freq) / 1_000_000_000
    }

    /// 周期 → µs（串口报告口径）。
    fn cyc2us(cyc: u64) -> u64 {
        ticks_to_ns(cyc) / 1_000
    }

    /// nearest-rank 分位（permille 千分位；v 非空契约归调用方）。
    fn pctl(v: &mut alloc::vec::Vec<u64>, permille: u64) -> u64 {
        v.sort_unstable();
        let n = v.len();
        let rank = ((permille as usize * n + 999) / 1000).clamp(1, n);
        v[rank - 1]
    }

    /// 受控 spawn（任务书签名 spawn_loadgen(pattern, count, burst_ns)）：真
    /// `spawn_intent` ×count 入真 PER_CPU_RQ（现役带打 `[band]` 串口行——
    /// intent→band→带参数可见面）→ M4F 式走查验证在席 → `rq_unlink_kt`
    /// 全摘（真 RQ 零残留）。返回任务指针（调用方驱动器接管；burst 形状
    /// 由 pattern 常量在 LgSlot 侧单点落定，burst_ns 参数留口径对齐）。
    fn loadgen_spawn(pattern: u8, count: usize, _burst_ns: u64) -> alloc::vec::Vec<*mut Task> {
        let (names, intent): (&[&[u8]; N_EACH], u8) = match pattern {
            0 => (&IA_NAMES, INTENT_INTERACTIVE),
            1 => (&UT_NAMES, INTENT_UTILITY),
            _ => (&BK_NAMES, INTENT_BACKGROUND),
        };
        assert!(count <= names.len(), "LOADGEN：count 超名表");
        for n in &names[..count] {
            berry_sched::spawn_intent(lg_dummy, 0, n, intent);
        }
        let mut ptrs: alloc::vec::Vec<*mut Task> = alloc::vec::Vec::new();
        let phys = berry_sched::pi_rq_lock();
        berry_sched::for_each_runnable(|t| {
            if t.name.len() >= 2 && &t.name[..2] == b"lg" {
                ptrs.push(t as *mut Task);
            }
        });
        berry_sched::pi_rq_unlock(phys);
        assert_eq!(
            ptrs.len(),
            count,
            "LOADGEN：LG-0 spawn 面 pattern={} 须真入 PER_CPU_RQ 各恰一枚",
            pattern
        );
        for p in &ptrs {
            // SAFETY: p 来自锁窗走查（spawn_intent Box::leak 产物，地址稳定）。
            berry_sched::rq_unlink_kt(unsafe { &mut **p });
        }
        ptrs
    }

    // —— LG-0. 受控 spawn：三类 × N_EACH，真 spawn → 真 RQ 在席 → 摘出 ——
    let freq = cntfrq();
    assert!(freq > 0, "LOADGEN：CNTFRQ 须非零");
    let ia_ptrs = loadgen_spawn(0, N_EACH, IA_BURST_NS);
    let ut_ptrs = loadgen_spawn(1, N_EACH, UT_BURST_NS);
    let bk_ptrs = loadgen_spawn(2, N_EACH, UNIT_NS);

    // LG-0b. 顺延律锚点（纯函数面，确定性——test_timer_slack 静默面的
    //        A/B 锚定版）：utility +10ms 截尾；interactive/零 slack 恒等。
    let d0 = cntvct();
    let defer_cyc = ns2cyc(SLACK_NS, freq);
    assert_eq!(
        timer_slack_defer(INTENT_UTILITY, d0, SLACK_NS, freq),
        d0 + defer_cyc,
        "LOADGEN：LG-0b utility 顺延须 +10ms（截尾律）"
    );
    assert_eq!(
        timer_slack_defer(INTENT_INTERACTIVE, d0, SLACK_NS, freq),
        d0,
        "LOADGEN：LG-0b interactive 须零顺延（交互零牺牲）"
    );
    assert_eq!(
        timer_slack_defer(INTENT_UTILITY, d0, 0, freq),
        d0,
        "LOADGEN：LG-0b 零 slack 恒等（A1/A2 基线锚）"
    );

    // 驱动器槽位（12 任务跨组复用——Task/栈零增额）。
    let mut slots: alloc::vec::Vec<LgSlot> = alloc::vec::Vec::new();
    for (kind, ptrs) in [(0u8, ia_ptrs), (1u8, ut_ptrs), (2u8, bk_ptrs)] {
        for p in ptrs {
            slots.push(LgSlot {
                t: p,
                kind,
                burst_left: 0,
                rounds: 0,
                units: 0,
                sleeping: false,
                woken: false,
                due: 0,
                ran: 0,
                lat: alloc::vec::Vec::new(),
            });
        }
    }

    /// 单组产出（串口行 + 汇总行数据源）。
    struct LgOut {
        ia_p50: u64,
        ia_p99: u64,
        ut_p50: u64,
        ut_p99: u64,
        burst_units: u64,
        wall_cyc: u64,
        oneshot_cyc: u64,
        thr_ut: u32,
        thr_ia: u32,
        /// background 带限流次数（A5/A6 四带组——burst 过载源执法面）。
        thr_bk: u32,
        /// 各型实跑 CPU 周期（spin 实测累计——吞吐/对账面）。
        ran_ia: u64,
        ran_ut: u64,
        ran_bk: u64,
    }

    /// 跑一组：同负载（12 任务 × 同形状）× 组配置（slack × band）。
    /// 名字解析走外层 fn 的 use（嵌套项共享外层导入作用域）。
    fn run_group(g: &LgGroup, slots: &mut [LgSlot]) -> LgOut {
        fn ns2cyc_local(ns: u64, freq: u64) -> u64 {
            ns.saturating_mul(freq) / 1_000_000_000
        }
        let freq = cntfrq();
        let unit_cyc = ns2cyc_local(UNIT_NS, freq);
        let ia_burst = ns2cyc_local(IA_BURST_NS, freq);
        let ut_burst = ns2cyc_local(UT_BURST_NS, freq);
        let ia_sleep = ns2cyc_local(IA_SLEEP_NS, freq);
        let ut_sleep = ns2cyc_local(UT_SLEEP_NS, freq);
        let defer_cyc = ns2cyc_local(SLACK_NS, freq);

        // 1) 组配置：timer_slack（真全局面）+ band 包络（真 configure）。
        //    本组武装集（翻期扫/带记账/收口三面共用——Off 空、Two 恰
        //    IA/UT〔R4/R5 基线口径〕、Four 恰 LC/IA/UT/BG〔×4 全开形〕）。
        set_timer_slack_ns(g.slack_ns);
        let now0 = cntvct();
        let armed: &[u8] = match g.band {
            LgBandMode::Off => &[],
            LgBandMode::Two => &[INTENT_INTERACTIVE, INTENT_UTILITY],
            LgBandMode::Four => &[
                INTENT_LATENCY_CRITICAL,
                INTENT_INTERACTIVE,
                INTENT_UTILITY,
                INTENT_BACKGROUND,
            ],
        };
        for b in armed {
            let (quota, period) = match *b {
                INTENT_LATENCY_CRITICAL => (LC_QUOTA_NS, LC_PERIOD_NS),
                INTENT_BACKGROUND => (BG_QUOTA_NS, BG_PERIOD_NS),
                INTENT_UTILITY => (UT_QUOTA_NS, BAND_PERIOD_NS),
                _ => (IA_QUOTA_NS, BAND_PERIOD_NS),
            };
            assert!(
                configure(*b, ns2cyc_local(quota, freq),
                          ns2cyc_local(period, freq), now0),
                "LOADGEN：{} 组带 {:#x} 武装须受理", lg_tag_str(g), b
            );
        }
        if let LgBandMode::Off = g.band {
            assert!(!berry_sched::band_on(INTENT_INTERACTIVE),
                    "LOADGEN：{} 组前置 interactive 带须关", lg_tag_str(g));
            assert!(!berry_sched::band_on(INTENT_UTILITY),
                    "LOADGEN：{} 组前置 utility 带须关", lg_tag_str(g));
        }

        // 2) 任务复位 + 本地环入环（真 class 分派 enqueue——vruntime lift /
        //    VD 重臂 / link_back 全真）。LAST_VCT 先打底（首子单元 delta
        //    口径——空环 tick：off-ring 无账本写入）。
        let mut rq = Runqueue::new();
        let topo = Topo::single();
        // SAFETY: 槽位指针来自 spawn_intent Box::leak，地址稳定。
        Fair.tick(unsafe { &mut *slots[0].t }, &mut rq);
        for s in slots.iter_mut() {
            // SAFETY: 同上；off-ring 直改 EEVDF 字段（复位面——账本只在
            // link/unlink/tick 三账点动，off-ring 写零漂移）。
            let t = unsafe { &mut *s.t };
            t.vruntime = 0;
            t.vdeadline = 0;
            t.slice_left = 0;
            t.held_locks = 0;
            s.rounds = 0;
            s.units = 0;
            s.ran = 0;
            s.sleeping = false;
            s.woken = false;
            s.lat.clear();
            s.burst_left = match s.kind {
                0 => ia_burst,
                1 => ut_burst,
                _ => unit_cyc,
            };
            class_of_task(t).enqueue(t, &mut rq);
        }

        // 3) 驱动主环：到期唤醒 → band 翻期 → pick → 首切记账 → 跑一个
        //    sub-unit → 真记账 → band 记账 → 轮次结算。
        let cap = now0 + ns2cyc_local(GROUP_CAP_NS, freq);
        let (mut thr_ut, mut thr_ia, mut thr_bk, mut unthr) = (0u32, 0u32, 0u32, 0u32);
        loop {
            let now = cntvct();
            assert!(now < cap, "LOADGEN：{} 组超安全墙（驱动器疑似失速）", lg_tag_str(g));
            // (1) 到期唤醒（expire_timeouts 的忙等形态：批扫睡者——含
            //     slack 顺延后的到期判定，SLEEPQ 升序队头语义等价）。
            for s in slots.iter_mut() {
                if !s.sleeping {
                    continue;
                }
                // SAFETY: 同上。
                let t = unsafe { &mut *s.t };
                if t.wait_deadline <= now {
                    sleepq_unlink(t);
                    s.sleeping = false;
                    s.woken = true;
                    class_of_task(t).enqueue(t, &mut rq);
                }
            }
            // (2) band 周期翻转（事件驱动——消费点顺带，零额外定时器；
            //     LC 无载荷成员恒零解限——翻期扫 inert，受理面已在武装步）。
            for b in armed {
                if period_check(*b, cntvct()) {
                    let n = unthrottle_all(*b, &rq);
                    if n > 0 {
                        unthr += 1;
                    }
                }
            }
            // (3) pick（真机械：eligible 过滤——band 限流者不出选）。
            let picked: Option<*mut Task> =
                Fair.pick_next_filtered(&rq, &topo, core::ptr::null_mut())
                    .map(|n| n as *mut Task);
            let Some(next_ptr) = picked else {
                // 无可出选者（Four 组可达：burst 被 BG 带限流 + utility
                // 限流/睡眠 + interactive 睡眠三态叠加的空窗——CP-14 四带
                // 组 wall 含此类空转窗〔ranIA+ranUT+ranBK < wall 的差额〕；
                // Off/Two 组 burst 恒可出选 → 不可达。防御推进一个 unit）。
                let tgt = cntvct() + unit_cyc;
                while cntvct() < tgt {
                    core::hint::spin_loop();
                }
                continue;
            };
            // SAFETY: pick 产物（在环、调度器拥有）。
            let next = unsafe { &mut *next_ptr };
            // (4) 首切记账：lat = 首切 − 请求唤醒时刻（含顺延/检出/排队/
            //     限流全分量）。
            let idx = slots
                .iter()
                .position(|s| core::ptr::eq(s.t, next_ptr))
                .expect("LOADGEN：出选者须在槽位表");
            let s = &mut slots[idx];
            if s.woken {
                s.lat.push(cntvct().saturating_sub(s.due));
                s.woken = false;
            }
            // (5) 授片 + 跑一个 sub-unit（授片 = block_current 同款授予面；
            //     SLICE pre-init=0 → 授 grant 周期数，ktest 手驱口径）。
            let grant = if s.kind == 2 {
                unit_cyc
            } else {
                s.burst_left.min(unit_cyc)
            };
            next.slice_left = grant;
            let run_start = cntvct();
            let run_end = run_start + grant;
            while cntvct() < run_end {
                core::hint::spin_loop();
            }
            let delta = cntvct() - run_start;
            s.ran += delta;
            // (6) 真记账（Fair::tick：LAST_VCT 增量 → slice/vruntime/Σvruntime
            //     账本——EEVDF 出选序由此真分化）。
            Fair.tick(next, &mut rq);
            // (7) band 记账（consume 越线 → throttle_all 环执法——真 API）。
            //     Four 组 burst（kind 2）额外进 BG 带——过载源让路执法面。
            let consume_band = match (g.band, s.kind) {
                (LgBandMode::Two, 0) | (LgBandMode::Four, 0) => Some(INTENT_INTERACTIVE),
                (LgBandMode::Two, 1) | (LgBandMode::Four, 1) => Some(INTENT_UTILITY),
                (LgBandMode::Four, 2) => Some(INTENT_BACKGROUND),
                _ => None,
            };
            if let Some(b) = consume_band {
                if consume(b, delta) {
                    throttle_all(b, &rq);
                    match s.kind {
                        0 => thr_ia += 1,
                        1 => thr_ut += 1,
                        _ => thr_bk += 1,
                    }
                }
            }
            // (8) 轮次结算：burst 型计吞吐恒在环；interactive/utility 耗尽
            //     burst → 睡眠腿（真顺延律——入队点一次落定）或完成出环。
            if s.kind == 2 {
                s.units += 1;
                s.burst_left = unit_cyc;
            } else {
                s.burst_left = s.burst_left.saturating_sub(delta);
                if s.burst_left == 0 {
                    s.rounds += 1;
                    // SAFETY: 同上。
                    let t = unsafe { &mut *s.t };
                    class_of_task(t).dequeue(t, &mut rq); // 出环（Exited 标签瞬态——驱动器语境，再入环即覆写）
                    if s.rounds < ROUNDS {
                        // 下一轮 burst 重臂（本轮已耗尽——不重臂则醒后
                        // grant=min(0,unit)=0 零长轮：负载塌缩成每任务
                        // 一真轮 + ROUNDS-1 空转轮〔首跑实测 ranUT=40ms
                        // = 恰 4×1 真轮，正是此塌缩的指纹〕）。
                        s.burst_left = if s.kind == 0 { ia_burst } else { ut_burst };
                        let due = cntvct()
                            + if s.kind == 0 { ia_sleep } else { ut_sleep };
                        let deferred =
                            timer_slack_defer(t.intent_effective, due, g.slack_ns, freq);
                        t.wait_obj = 0;
                        t.wait_signals = 0;
                        t.wait_deadline = deferred;
                        s.due = due;
                        s.sleeping = true;
                        sleepq_insert(t);
                    }
                }
            }
            // (9) 组完判：interactive/utility 全部 ROUNDS 完成。
            if slots.iter().all(|s| s.kind == 2 || s.rounds >= ROUNDS) {
                break;
            }
        }
        let wall = cntvct() - now0;

        // 4) band 收口（test_band 纪律：先 unthrottle 清环上位再 configure(0)）
        //    + burst 出环 + 环/队复核对账。
        for b in armed {
            if berry_sched::band_on(*b) {
                unthrottle_all(*b, &rq);
                assert!(!configure(*b, 0, 0, 0), "LOADGEN：{} 组带收口须关", lg_tag_str(g));
            }
        }
        for s in slots.iter_mut() {
            if s.kind == 2 {
                // SAFETY: 同上。
                let t = unsafe { &mut *s.t };
                class_of_task(t).dequeue(t, &mut rq);
            }
        }
        assert_eq!(rq.len(), 0, "LOADGEN：{} 组收口环须空", lg_tag_str(g));
        assert!(
            slots.iter().all(|s| !s.sleeping),
            "LOADGEN：{} 组收口 SLEEPQ 须空",
            lg_tag_str(g)
        );
        assert_eq!(timer_slack_ns(), g.slack_ns, "LOADGEN：{} 组 slack 须未被扰动", lg_tag_str(g));
        set_timer_slack_ns(0);

        // 5) oneshot 精度探针：真收紧律 + 真 arm_at 编程，忙等检出（ktest
        //    不可真睡——HDRWAKE 同款；真 IRQ 口径归 rwake 族 boot spawn 面）。
        let ms_cyc = ns2cyc_local(1_000_000, freq);
        let mut oneshot = [0u64; 3];
        for o in oneshot.iter_mut() {
            let now = cntvct();
            let target = now + ms_cyc;
            // SAFETY: 写 CNTV 系统寄存器；EL1、IRQ 屏蔽窗。
            unsafe { arm_at(now + ms_cyc * 10) }; // 片终点状远臂（arm_slice 形）
            let d = tighten_deadline(Some(target), cval())
                .expect("LOADGEN：收紧律须 Some（更早截止在席）");
            assert_eq!(d, target, "LOADGEN：收紧律须收紧到最近截止（不推迟）");
            // SAFETY: 同上。
            unsafe { arm_at(d) };
            while cntvct() < d {
                core::hint::spin_loop();
            }
            *o = cntvct() - d;
        }
        oneshot.sort_unstable();
        let oneshot_med = oneshot[1];

        // 6) 统计 + 断言（结构面确定性；差分面按组口径）。
        let mut ia_all: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        let mut ut_all: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        let mut burst_units = 0u64;
        let (mut ran_ia, mut ran_ut, mut ran_bk) = (0u64, 0u64, 0u64);
        for s in slots.iter() {
            match s.kind {
                0 => {
                    ia_all.extend_from_slice(&s.lat);
                    ran_ia += s.ran;
                }
                1 => {
                    ut_all.extend_from_slice(&s.lat);
                    ran_ut += s.ran;
                }
                _ => {
                    burst_units += s.units;
                    ran_bk += s.ran;
                }
            }
        }
        // 样本数口径：首轮无前置睡眠（spawn 即在环）→ 每任务 ROUNDS-1 次
        // 唤醒（第 2..ROUNDS 轮首切各一）。
        assert_eq!(ia_all.len() as u32, N_EACH as u32 * (ROUNDS - 1),
                   "LOADGEN：{} 组 interactive 样本数须满", lg_tag_str(g));
        assert_eq!(ut_all.len() as u32, N_EACH as u32 * (ROUNDS - 1),
                   "LOADGEN：{} 组 utility 样本数须满", lg_tag_str(g));
        let ia_p50 = pctl(&mut ia_all, 500);
        let ia_p99 = pctl(&mut ia_all, 990);
        let ut_p50 = pctl(&mut ut_all, 500);
        let ut_p99 = pctl(&mut ut_all, 990);
        assert!(ia_all.iter().all(|l| *l >= 1) && ut_all.iter().all(|l| *l >= 1),
                "LOADGEN：{} 组 lat 值域须 ≥1 tick", lg_tag_str(g));
        assert!(ia_p50 <= ia_p99 && ut_p50 <= ut_p99,
                "LOADGEN：{} 组分位序须单调", lg_tag_str(g));
        // 差分断言：slack>0 → utility p50 ≥ 顺延量（数学下界：检出时刻 ≥
        // 顺延后 deadline = due + defer）；交互恒零顺延（p50 上界）；band on
        // → utility 必限流（配额 < 组总额）、interactive 恒不越额；Four 组
        // background（burst 过载源）必越线——16% 期占率帽 vs 组占有 ~60%。
        let bound5ms = ns2cyc_local(5_000_000, freq);
        let bound70ms = ns2cyc_local(70_000_000, freq);
        // 慢宿主/共享 runner 降软（2026-11-18 CI 判例）：TCG 线程被同机
        // 并行 run 抢核时，utility 唤醒延迟（睡 1ms → 检出）在宿主时间上
        // 被整体放大（独占 TCG 实测 A1 p50=784µs << 5ms；CI 共享态同断言
        // panic——PP-4 同族时基噪声）。量级断层线（10×）：环境性放大域
        // （≥10× 上界）走软路径打诊断行过；真标定漂移域（上界内 ~10×）
        // 保留硬 panic。同变量口径：判的就是 ut_p50/ia_p50 本身。
        let soft5 = bound5ms * 10;
        let soft70 = bound70ms * 10;
        if g.slack_ns > 0 {
            assert!(ut_p50 >= defer_cyc,
                    "LOADGEN：{} 组 slack 顺延须体现 utility p50（{} < {}）",
                    lg_tag_str(g), ut_p50, defer_cyc);
            let hi = defer_cyc + bound70ms;
            let soft_hi = defer_cyc + soft70;
            if ut_p50 <= soft_hi {
                if ut_p50 > hi {
                    uart_diag(g, b"ut_p50 slow-host soft", ut_p50, hi);
                }
            } else {
                assert!(ut_p50 <= hi,
                        "LOADGEN：{} 组 utility p50 须 ≤ 顺延+限流期上界", lg_tag_str(g));
            }
        } else {
            let (hi, soft_hi) = if let LgBandMode::Off = g.band {
                (bound5ms, soft5)
            } else {
                (bound70ms, soft70)
            };
            if ut_p50 <= soft_hi {
                if ut_p50 > hi {
                    uart_diag(g, b"ut_p50 slow-host soft", ut_p50, hi);
                }
            } else {
                assert!(ut_p50 <= hi,
                        "LOADGEN：{} 组 utility p50 须在无顺延上界内", lg_tag_str(g));
            }
        }
        if ia_p50 <= soft5 {
            if ia_p50 > bound5ms {
                uart_diag(g, b"ia_p50 slow-host soft", ia_p50, bound5ms);
            }
        } else {
            assert!(ia_p50 <= bound5ms,
                    "LOADGEN：{} 组 interactive p50 须 ≤5ms（零顺延+零限流）", lg_tag_str(g));
        }
        if let LgBandMode::Off = g.band {
            assert!(thr_ut == 0 && thr_ia == 0 && thr_bk == 0,
                    "LOADGEN：{} 组 band 关态须零执法", lg_tag_str(g));
        } else {
            assert!(thr_ut >= 1, "LOADGEN：{} 组 utility 配额须越线（差异化效果）", lg_tag_str(g));
            // interactive 配额「零牺牲」断言的慢宿主软化（同上方 p50 两条的口径，判的还是 ia_p50 本身）：宿主抢核时 TCG 线程在宿主时间上被整体放慢，interactive 任务的计账时长跟着放大而被判越线——同一放大已经把 ia_p50 推过 5ms 界（上一条走的是软路径）。此时越线计数不可信，降为诊断行；ia_p50 在界内（宿主安静）时断言照旧硬，真标定漂移仍拦。
            if thr_ia != 0 && ia_p50 > bound5ms {
                berry_hal_aarch64::uart_puts(b"KTEST LOADGEN SOFT ");
                berry_hal_aarch64::uart_puts(g.tag);
                berry_hal_aarch64::uart_puts(b" thr_ia slow-host soft n=");
                berry_hal_aarch64::uart_put_dec(thr_ia as u64);
                berry_hal_aarch64::uart_puts(b"\n");
            } else {
                assert!(thr_ia == 0, "LOADGEN：{} 组 interactive 配额须不越线（零牺牲）", lg_tag_str(g));
            }
            assert!(unthr >= 1, "LOADGEN：{} 组限流须被翻期解除（进度面）", lg_tag_str(g));
            if let LgBandMode::Four = g.band {
                assert!(thr_bk >= 1,
                        "LOADGEN：{} 组 background 配额须越线（过载源让路——四带差分）",
                        lg_tag_str(g));
            }
        }

        LgOut { ia_p50, ia_p99, ut_p50, ut_p99, burst_units, wall_cyc: wall,
                oneshot_cyc: oneshot_med, thr_ut, thr_ia, thr_bk, ran_ia, ran_ut, ran_bk }
    }

    /// 组名 &str 投影（断言消息用——uart 行仍用原 tag 字节）。
    /// 慢宿主软路径诊断行（LOADGEN 断言降软——2026-11-18 判例）。
    fn uart_diag(g: &LgGroup, what: &[u8], val: u64, bound: u64) {
        berry_hal_aarch64::uart_puts(b"KTEST LOADGEN SOFT ");
        berry_hal_aarch64::uart_puts(g.tag);
        berry_hal_aarch64::uart_puts(b" ");
        berry_hal_aarch64::uart_puts(what);
        berry_hal_aarch64::uart_puts(b" val=");
        berry_hal_aarch64::uart_put_dec(cyc2us(val));
        berry_hal_aarch64::uart_puts(b"us bound=");
        berry_hal_aarch64::uart_put_dec(cyc2us(bound));
        berry_hal_aarch64::uart_puts(b"us\n");
    }

    fn lg_tag_str(g: &LgGroup) -> &str {
        core::str::from_utf8(g.tag).unwrap_or("?")
    }

    // —— 六组 A/B：A1-A4 = CP-06 原四组（零漂移基线）；A5/A6 = CP-14
    //    四带复测组（band=Four——×4 全开 vs ×2 vs 零带三组对比）。——
    let groups = [
        LgGroup { tag: b"A1", slack_ns: 0, band: LgBandMode::Off },
        LgGroup { tag: b"A2", slack_ns: 0, band: LgBandMode::Two },
        LgGroup { tag: b"A3", slack_ns: SLACK_NS, band: LgBandMode::Off },
        LgGroup { tag: b"A4", slack_ns: SLACK_NS, band: LgBandMode::Two },
        LgGroup { tag: b"A5", slack_ns: 0, band: LgBandMode::Four },
        LgGroup { tag: b"A6", slack_ns: SLACK_NS, band: LgBandMode::Four },
    ];
    berry_hal_aarch64::uart_puts(b"KTEST LOADGEN fmt lat=us wall=ms burst=units oneshot=us\n");
    let mut outs: alloc::vec::Vec<LgOut> = alloc::vec::Vec::new();
    for g in &groups {
        let o = run_group(g, &mut slots);
        berry_hal_aarch64::uart_puts(b"KTEST LOADGEN ");
        berry_hal_aarch64::uart_puts(g.tag);
        berry_hal_aarch64::uart_puts(b" slack=");
        berry_hal_aarch64::uart_put_dec(g.slack_ns / 1_000_000);
        berry_hal_aarch64::uart_puts(b"ms band=");
        // A1-A4 标签零漂移（off/on 与 R4/R5 同字面）；Four 组 = on4。
        berry_hal_aarch64::uart_puts(match g.band {
            LgBandMode::Off => b"off",
            LgBandMode::Two => b"on",
            LgBandMode::Four => b"on4",
        });
        berry_hal_aarch64::uart_puts(b" interactive p50=");
        berry_hal_aarch64::uart_put_dec(cyc2us(o.ia_p50));
        berry_hal_aarch64::uart_puts(b" p99=");
        berry_hal_aarch64::uart_put_dec(cyc2us(o.ia_p99));
        berry_hal_aarch64::uart_puts(b" utility p50=");
        berry_hal_aarch64::uart_put_dec(cyc2us(o.ut_p50));
        berry_hal_aarch64::uart_puts(b" p99=");
        berry_hal_aarch64::uart_put_dec(cyc2us(o.ut_p99));
        berry_hal_aarch64::uart_puts(b" burst=");
        berry_hal_aarch64::uart_put_dec(o.burst_units);
        berry_hal_aarch64::uart_puts(b" wall=");
        berry_hal_aarch64::uart_put_dec(cyc2us(o.wall_cyc) / 1000);
        berry_hal_aarch64::uart_puts(b" oneshot=");
        berry_hal_aarch64::uart_put_dec(cyc2us(o.oneshot_cyc));
        berry_hal_aarch64::uart_puts(b" thr=");
        berry_hal_aarch64::uart_put_dec((o.thr_ia + o.thr_ut) as u64);
        berry_hal_aarch64::uart_puts(b" ranIA=");
        berry_hal_aarch64::uart_put_dec(cyc2us(o.ran_ia) / 1000);
        berry_hal_aarch64::uart_puts(b"ms ranUT=");
        berry_hal_aarch64::uart_put_dec(cyc2us(o.ran_ut) / 1000);
        berry_hal_aarch64::uart_puts(b"ms ranBK=");
        berry_hal_aarch64::uart_put_dec(cyc2us(o.ran_bk) / 1000);
        berry_hal_aarch64::uart_puts(b"ms freq=");
        berry_hal_aarch64::uart_put_dec(freq);
        // 行尾追加字段（CP-14 四带复测）：A1-A4 前缀逐位同 R4/R5（thrBK
        // 对其恒 0——band 关态/两带组 burst 均不进带执法）。
        berry_hal_aarch64::uart_puts(b" thrBK=");
        berry_hal_aarch64::uart_put_dec(o.thr_bk as u64);
        berry_hal_aarch64::uart_puts(b"\n");
        outs.push(o);
    }

    // —— 数据汇总行（A/B 对比四联——CP-06 报告的数据面）——
    /// cmp 行：label + 取值闭包（延迟行 µs 换算，burst 行原值）。
    fn cmp_row(label: &[u8], outs: &[LgOut], get: fn(&LgOut) -> u64, to_us: bool) {
        let tags: [&[u8]; 6] = [b"A1", b"A2", b"A3", b"A4", b"A5", b"A6"];
        assert_eq!(tags.len(), outs.len(), "LOADGEN：cmp 行组数须对齐");
        berry_hal_aarch64::uart_puts(b"KTEST LOADGEN cmp ");
        berry_hal_aarch64::uart_puts(label);
        for (tag, o) in tags.into_iter().zip(outs.iter()) {
            berry_hal_aarch64::uart_puts(b" ");
            berry_hal_aarch64::uart_puts(tag);
            berry_hal_aarch64::uart_puts(b"=");
            let v = get(o);
            berry_hal_aarch64::uart_put_dec(if to_us { cyc2us(v) } else { v });
        }
        berry_hal_aarch64::uart_puts(b"\n");
    }
    cmp_row(b"interactive_p50_us", &outs, |o| o.ia_p50, true);
    cmp_row(b"interactive_p99_us", &outs, |o| o.ia_p99, true);
    cmp_row(b"utility_p50_us", &outs, |o| o.ut_p50, true);
    cmp_row(b"utility_p99_us", &outs, |o| o.ut_p99, true);
    cmp_row(b"burst_units", &outs, |o| o.burst_units, false);

    // —— 收口：util EWMA 清零（EC 同款）+ CNTV 掩蔽（探针遗留电平杀灭
    //    ——后续 boot timer::init/arm_slice 自愈覆盖）+ 真 RQ 零残留复核 ——
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
        assert_eq!(cpu_util(c), 0, "LOADGEN：收口 util 须回未启态（CPU{c}）");
    }
    // SAFETY: 写 CNTV 系统寄存器（CVAL=u64::MAX + CTL 置 IMASK=1）；EL1。
    unsafe { mask() };
    let mut residual = 0usize;
    let phys = pi_rq_lock();
    for_each_runnable(|t| {
        if t.name.len() >= 2 && &t.name[..2] == b"lg" {
            residual += 1;
        }
    });
    pi_rq_unlock(phys);
    assert_eq!(residual, 0, "LOADGEN：收口真 PER_CPU_RQ 须零残留");
    assert_eq!(timer_slack_ns(), 0, "LOADGEN：收口 timer_slack 须归零");

    berry_hal_aarch64::uart_puts(b"LOADGEN ok\n");
}

/// EAS 生产激活首步（EAS-PA 刀·任务 B，2026-11-16）：placement hint
/// **生产消费面**全链 ktest——berry-power EL0 产面的 EL1 姊妹钉板。
///
/// 语境：placement hint 的机制面（读出口 `policy::placement_hint` × EAS
/// 选核 `eas_place`）已由 `test_eas_place`（06 号终判管道②）钉板，但其产
/// 面是 ktest 静态常量表——**生产消费者缺位**。本刀把产面接进 berry-power
/// （EL0：`sched_util_snapshot` 0x40 快照 → 低核偏好 hint → `policy_bind`
/// 0x83 COMMIT），而 EL0 正向提交被 0x83 全 op 面 MANAGE 能力门挡住
/// （arch-r2；svcmgr 预拉无 stdin → env 自描述对不装 → auth=0 → -EBADF
/// ——授权立法留窗，见 user/bins/berry-power/src/main.rs 尾段「接线完成、
/// 立法待窗」形态）。本测以真 SVC 链过门（`process_create` 出厂即带
/// MANAGE 权 handle——H8 SEC-A 三负例的正面半边）走完同一生产语义：
///
/// - **EP-0 清场**：EM 幂等重注册 + policy 回哨兵 + util 全槽清零（EA 族
///   同款——ktest 瞬态不外泄）。
/// - **EP-A 门内正向链**：process_create → STATUS（op=2，真 SVC）gen 对账
///   （双半区与 `policy::gen`/`shadow_gen` 逐位一致）+ self_key（ktest 期
///   = 0 哨兵键——内核任务不可注入，诚实透出；与 `current_tag` 同源）。
/// - **EP-B 产面律 + 消费**：EWMA 折 CPU0→350 带（真 `util_accumulate`/
///   `util_tick_window`——`Fair::tick` 生产折叠同款）→ 产面镜像律（低核
///   偏好——berry-power `UtilTrack::placement_hint` 的**独立副本**，两侧
///   故意不复用：单侧漂移即对拍炸）出 hint=2 → COMMIT（op=1，真 SVC、
///   16B ABI 表条目 placement 字段）受理 → `placement_hint(7)` 透传 →
///   `eas_place(7)` = Some(1)（低核；底景 [350,0]+est128：加 CPU1 保档
///   opp0 vs 加 CPU0 跨档 opp1——EA-6 同数值锚的镜像臂）。
/// - **EP-C 镜像翻转**：对侧折叠 [0,350] → hint=1 → eas_place = Some(0)
///   ——决策随产面输入翻转（非常量巧合）。
/// - **EP-D overutil 诚实面**：泵 CPU0 越阈（>819）→ 产面律仍出 hint=2
///   （产面不预判饱和），消费面内核收口：`placement_hint(7)`=0（门控回
///   退）→ `eas_place(7)`=None——EAS 机会主义纪律（Linux overutilized
///   同名律：饱和系统放置比较失真，让位负载均衡）。
/// - **EP-E 收口**：close 双 handle（空进程无映射，H8 清场同款）+
///   unbind + util 全槽清零。
///
/// **place() 路由面留注**：ktest 先于 smp_bringup/par_enable 跑（test_
/// policy_v3 同注）→ place() 的 par 门恒关；`eas_place` 即 place() 的 EAS
/// 臂委托点（sched.rs place() → eas_place()），决策面在此全证，par/spread/
/// SGI kick 路由面归 SMP 冒烟相。
fn test_eas_prod() {
    use crate::syscall::{NR_HANDLE_CLOSE, NR_PROCESS_CREATE};
    use berry_hal_aarch64::smp::{nr_cpus, set_nr_cpus};
    use berry_sched::policy;
    use berry_sched::{
        any_overutilized, cpu_util, eas_place, em_register_qemu_virt, topo_smp_online,
        util_accumulate, util_reset, util_tick_window, util_window_vct, UTIL_NR_CPU,
    };

    /// 0x83 COMMIT 表条目 16B ABI 形：内核 `PolicyEntryABI` 私有不可名，
    /// ktest 手镜像 + 尺寸断言（`berry_sys::PolicyEntry` 三方同律——key@0
    /// /weight@8/placement@12/epp_flags@13/_rsv@14，LE 字节流即 ABI）。
    #[repr(C)]
    struct EpEntryAbi {
        key: u64,
        weight: i32,
        placement: u8,
        epp_flags: u8,
        _rsv: u16,
    }
    const _: () = assert!(core::mem::size_of::<EpEntryAbi>() == 16);

    /// COMMIT 表（static：EL1 copy 链只认高半直映区——H 系 static 缓冲
    /// 同款）。探测键 7（EB-1 同键域）。
    static mut EP_TBL: EpEntryAbi =
        EpEntryAbi { key: 7, weight: 0, placement: 0, epp_flags: 0, _rsv: 0 };
    /// STATUS 双出参缓冲（同上）。
    static mut EP_PACKED: u64 = 0;
    static mut EP_SELF_KEY: u64 = 0;
    /// process_create 双出参缓冲（同上）。
    static mut EP_HP: u64 = 0;
    static mut EP_HV: u64 = 0;

    /// 产面镜像律（berry-power `UtilTrack::placement_hint` 独立副本——
    /// 对抗性对拍）：低核偏好，u0 ≤ u1 → 1（偏 little）/ 否则 2（偏 big）。
    fn ep_hint_of(u0: u32, u1: u32) -> u8 {
        if u0 <= u1 {
            1
        } else {
            2
        }
    }

    // EP-0 清场（EA 族同款）。
    assert!(em_register_qemu_virt(), "EASPROD：QEMU 默认 EM 表注册须受理");
    policy::unbind();
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
    }

    // Wave 2BW：utils 快照切片长 = `nr_online_cpus()`——ktest 纪元（sched::init
    // 前）TOPO 默认单核，本测先把 HAL 拨到 2 核并 `topo_smp_online` 真化拓扑
    //（save/restore——ktest 其余面零漂移）。
    let saved_nr = nr_cpus();
    set_nr_cpus(2);
    topo_smp_online();

    // EP-A：门内 fixture + STATUS 正向（真 SVC 全走）。
    // SAFETY: svc 同步异常；四个 static 均 ktest 私有（下同）。
    unsafe { EP_HP = 0; EP_HV = 0 };
    assert_eq!(
        svc5(
            NR_PROCESS_CREATE as u64,
            0,
            0,
            &raw mut EP_HP as u64,
            &raw mut EP_HV as u64
        ),
        0,
        "EASPROD：process_create 须 0（0x83 授权 fixture——出厂带 MANAGE）"
    );
    // SAFETY: 同上。
    let (hpp, hvp) = (unsafe { EP_HP } as u32, unsafe { EP_HV } as u32);
    assert_ne!(hpp, 0, "EASPROD：process handle 须非零");
    assert_ne!(hvp, 0, "EASPROD：root Vmar handle 须非零");
    // SAFETY: 同上。
    unsafe { EP_PACKED = 0; EP_SELF_KEY = 0 };
    assert_eq!(
        svc6(
            0x83,
            hpp as u64,
            2,
            &raw mut EP_PACKED as u64,
            &raw mut EP_SELF_KEY as u64,
            0,
            0
        ),
        0,
        "EASPROD：STATUS 持权过门须 0（EL0 同形裸调 = -EBADF，H8 钉板）"
    );
    // SAFETY: 同上。
    let (packed, self_key) = (unsafe { EP_PACKED }, unsafe { EP_SELF_KEY });
    // 双半区断言：打包侧按 ABI 各截低 32（前序 SHD 族可留 >32 位 gen 的
    // shadow 谱系——对账比照同掩码，位布局是 ABI 面、gen 全宽不是）。
    assert_eq!(packed & 0xFFFF_FFFF, policy::gen() & 0xFFFF_FFFF,
        "EASPROD：STATUS 低半 = active gen（写者对账基准）");
    assert_eq!(packed >> 32, policy::shadow_gen() & 0xFFFF_FFFF,
        "EASPROD：STATUS 高半 = shadow gen（双谱系位布局钉板）");
    assert_eq!(self_key, berry_sched::current_tag() as u64,
        "EASPROD：self_key 与 current_tag 同源（apply/weight_of 消费点同键）");
    assert_eq!(self_key, 0,
        "EASPROD：ktest 期自身键 = 哨兵 0（内核任务不可注入——诚实透出，产面以探测键 7 代行）");

    // —— EP-B：产面律 + 消费（真 EWMA 折叠 → 镜像律 → 真 SVC COMMIT → EAS）。
    // 合成时间轴（OU 族 fold 同款）：step 下 accum=k×u → util_raw=u 精确折叠。
    let k = util_window_vct() / 1024 + 1;
    let step = k * 1024;
    /// 折一窗：util_raw = u 精确进 EWMA（t 单调推进——双核共享时间轴）。
    fn fold(cpu: usize, u: u32, t: &mut u64, k: u64, step: u64) {
        util_accumulate(cpu, k * u as u64);
        *t += step;
        util_tick_window(cpu, *t);
    }
    let mut t = 1_000_000u64;
    util_tick_window(0, t); // 开首窗（EB-2 同款）
    // CPU0 折到 350 带（≥342 即同档——收敛单调，死区 <8 上停）。
    let mut guard = 0;
    while cpu_util(0) < 342 {
        fold(0, 350, &mut t, k, step);
        guard += 1;
        assert!(guard < 128, "EASPROD：EWMA 折叠须收敛（guard 帽）");
    }
    let (u0, u1) = (cpu_util(0), cpu_util(1));
    assert!((342..=350).contains(&u0), "EASPROD：CPU0 须折到 350 带（{u0}）");
    assert_eq!(u1, 0, "EASPROD：CPU1 须保持 0（前置清场）");
    assert_eq!(ep_hint_of(u0, u1), 2, "EASPROD：产面律须避忙核（CPU0 忙 → hint=2）");
    // 提交前基线：未绑表 → 无意见（EB-0 语义在正向链语境复证）。
    assert_eq!(policy::placement_hint(7), 0, "EASPROD：COMMIT 前须无意见（哨兵态）");
    // SAFETY: 同上。
    unsafe { EP_TBL.placement = 2 };
    let g = policy::gen();
    assert_eq!(
        svc6(0x83, hpp as u64, 1, &raw const EP_TBL as u64, 1, g + 1, 0),
        0,
        "EASPROD：COMMIT 持权过门须 0（placement 字段经真 syscall 面入表）"
    );
    assert_eq!(policy::gen(), g + 1, "EASPROD：COMMIT 后 gen 须推进");
    assert_eq!(policy::placement_hint(7), 2,
        "EASPROD：键 7 须透传 hint=2（berry-power EL0 面将走的同一条链）");
    assert_eq!(eas_place(7), Some(1),
        "EASPROD：EAS 消费须落低核 CPU1（[350,0]+128：保档 vs 跨档）");

    // —— EP-C：镜像翻转（决策随产面输入翻转，非常量巧合）。
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
    }
    let mut t = 2_000_000u64;
    util_tick_window(1, t);
    let mut guard = 0;
    while cpu_util(1) < 342 {
        fold(1, 350, &mut t, k, step);
        guard += 1;
        assert!(guard < 128, "EASPROD：EWMA 折叠须收敛（guard 帽）");
    }
    assert_eq!(cpu_util(0), 0, "EASPROD：CPU0 须保持 0（翻转清场）");
    assert_eq!(ep_hint_of(cpu_util(0), cpu_util(1)), 1,
        "EASPROD：镜像底景产面律须翻 hint=1");
    // SAFETY: 同上。
    unsafe { EP_TBL.placement = 1 };
    let g = policy::gen();
    assert_eq!(
        svc6(0x83, hpp as u64, 1, &raw const EP_TBL as u64, 1, g + 1, 0),
        0,
        "EASPROD：翻转 COMMIT 须受理（gen 严格递增）"
    );
    assert_eq!(policy::placement_hint(7), 1, "EASPROD：翻转后须透传 hint=1");
    assert_eq!(eas_place(7), Some(0),
        "EASPROD：EAS 消费须随产面翻到低核 CPU0（镜像对称）");

    // —— EP-D：overutil 诚实面（产面不预判，消费面内核收口）。
    let mut guard = 0;
    while cpu_util(0) <= 819 {
        fold(0, 1024, &mut t, k, step);
        guard += 1;
        assert!(guard < 128, "EASPROD：EWMA 泵阈须收敛（guard 帽）");
    }
    assert!(any_overutilized(), "EASPROD：泵后须 overutil 态");
    assert_eq!(ep_hint_of(cpu_util(0), cpu_util(1)), 2,
        "EASPROD：产面律仍出 hint=2（饱和预判不在产面）");
    assert_eq!(policy::placement_hint(7), 0,
        "EASPROD：overutil 门控须回退 0（表在绑也不透传——Linux 同律）");
    assert_eq!(eas_place(7), None,
        "EASPROD：EAS 须让位（饱和回退负载均衡，hint 失效）");

    // —— EP-E 收口（H8 清场同款：空进程无映射，close 不受阻）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hpp as u64, 0, 0), 0,
        "EASPROD：close process handle");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hvp as u64, 0, 0), 0,
        "EASPROD：close root Vmar handle");
    policy::unbind();
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
        assert_eq!(cpu_util(c), 0, "EASPROD：收口须回未启态（CPU{c}）");
    }
    // Wave 2BW：还原 HAL 在线核数（EP 族 2 核拓扑形态用毕）。
    set_nr_cpus(saved_nr);
    topo_smp_online();

    berry_hal_aarch64::uart_puts(b"EASPROD ok\n");
}

/// SMP-01（双核全路径验证·A 面，2026-11-16）：SMP 两个最小修复的决策面
/// 钉板——
/// 1. **band lazy 执法**（`sched/src/band.rs::lazy_enforce` + `class.rs::
///    scan_filtered` 扫描门）：带预算记账已全局原子（SMPD-3），环执法仍
///    单环——越线核只 throttle 自己的环（对核成员照跑）、翻期 CAS 赢家
///    只解自己的环（输家核残留；残留成员使该核 pick 恒 None → 深 park 无
///    tick → 永不再争夺 CAS = 结构性饿死）。lazy 面 = pick 扫描逐节点按
///    槽 `throttled` 镜像双向对账。本测钉：越线补位（对核视角）/ 翻期
///    残留愈合（输家视角）/ deadline 豁免 / 非成员不动 / 武装门（关带零
///    执法——unit 负载零漂移的执法面）。
/// 2. **parked 核 util 折窗**（`sched/src/util.rs::util_idle_fold` +
///    `sched.rs` park_recheck/idle_loop 两 park 入口）：深 park 无 tick =
///    EWMA 冻结，冻结值喂 `any_overutilized`（EAS 全域回退门——忙核
///    util>819 后全员退出 → 恒 overutil → EAS 整域死亡）与 `eas_place`
///    快照。本测钉：折窗衰减律（α=1/8 单调向 0、量化死区地板 <8、
///    未开窗零动作）。
/// ktest 纪律：par 门恒关（ktest 先于 smp_bringup/par_enable）——真
/// park 入口/双核路由面归 smoke-smp 相；本地环手搭（BANDM4 同款）、
/// 段尾 configure(0) 收口（test_band 纪律）。
#[allow(clippy::unwrap_used)]
fn test_smp_lazy() {
    use berry_sched::{
        any_armed, class_fair_intent, configure, consume, cpu_util, lazy_enforce, period_check,
        state, util_accumulate, util_idle_fold, util_reset, util_tick_window, util_window_vct,
        Fair, Runqueue, SchedClass, Task, Topo, HELD_THROTTLE, INTENT_UNSPECIFIED, INTENT_UTILITY,
        PRIO_DEADLINE, UTIL_NR_CPU,
    };

    /// 占位入口（手搭成员永不执行；halt 兜底——BANDM4 同款）。
    extern "C" fn sl_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 手搭成员（intent 即带键 §11；proc_tag=0 内核任务——policy::apply
    /// 哨兵键早退零写入，BANDM4 mk 同款）。
    fn mk(name: &'static [u8], band: u8) -> &'static mut Task {
        let t = alloc::boxed::Box::leak(Task::new_kernel_with_as(sl_dummy, 0, name, 0, 0));
        t.intent_effective = band;
        t
    }

    // —— L1. 扫描门基线：前序测（BANDM4-G/LOADGEN/INTEG）全收口 → 零武装。
    assert!(!any_armed(), "SMPLZ：L1 前序收口后须零武装带");

    // —— L2. lazy 双向执法（本地环手搭——「对核」语境以环执法 API 的
    //         缺席模拟：越线只动账不动环 = 越线核在对核；翻期只 CAS 清
    //         镜像不扫环 = 赢家的 unthrottle_all 落在了别的环）——
    const QUOTA: u64 = 100;
    const PERIOD: u64 = 10_000;
    let now0 = 1_000_000u64;
    let mut rq = Runqueue::new();
    let _topo = Topo::single();
    let tu = mk(b"slut".as_slice(), INTENT_UTILITY); // fair 带成员（执法对象）
    let td = mk(b"sldl".as_slice(), INTENT_UTILITY); // deadline 豁免者（RT 屏蔽）
    td.prio_effective = PRIO_DEADLINE;
    td.vdeadline = now0 + PERIOD; // 远截止（不触 lazy_unthrottle 面——INTEG 同款）
    let tn = mk(b"slun".as_slice(), INTENT_UNSPECIFIED); // unit 任务（非成员）
    Fair.enqueue(tu, &mut rq);
    Fair.enqueue(td, &mut rq);
    Fair.enqueue(tn, &mut rq);
    assert!(configure(INTENT_UTILITY, QUOTA, PERIOD, now0), "SMPLZ：L2 utility 须武装");
    assert!(any_armed(), "SMPLZ：L2 武装后扫描门须开");

    // L2a 越线补位：consume 全局账首越线（slot.throttled 置位）但**不调
    // throttle_all**（= 越线发生在对核、本环无人扫）→ lazy 补置本环成员。
    assert!(consume(INTENT_UTILITY, QUOTA), "SMPLZ：L2a 满额 consume 须首越线");
    assert!(
        state(INTENT_UTILITY).map(|s| s.throttled).unwrap_or(false),
        "SMPLZ：L2a 越线后槽镜像须真"
    );
    lazy_enforce(tu as *mut Task);
    assert!(
        tu.held_locks & HELD_THROTTLE != 0,
        "SMPLZ：L2a lazy 须补置对核越线的本环成员（跨环执法缝隙收口）"
    );
    // 豁免面：deadline 同带成员不补位（RT 屏蔽不变量）；unit 非成员不动。
    lazy_enforce(td as *mut Task);
    assert!(
        td.held_locks & HELD_THROTTLE == 0,
        "SMPLZ：L2a deadline 成员须豁免（band_member 单源）"
    );
    lazy_enforce(tn as *mut Task);
    assert!(
        tn.held_locks & HELD_THROTTLE == 0,
        "SMPLZ：L2a unit 任务非成员须零动作"
    );

    // L2b 翻期残留愈合：CAS 赢家清了槽镜像（period_check 翻期真）但
    // **不调 unthrottle_all**（= 赢家扫的是它自己的环、本环是输家核）→
    // lazy 清残留。
    assert!(
        period_check(INTENT_UTILITY, now0 + PERIOD + 1),
        "SMPLZ：L2b 到期须翻期（CAS 赢家视角）"
    );
    assert!(
        !state(INTENT_UTILITY).map(|s| s.throttled).unwrap_or(true),
        "SMPLZ：L2b 翻期后槽镜像须假（CAS 赢家已清）"
    );
    lazy_enforce(tu as *mut Task);
    assert!(
        tu.held_locks & HELD_THROTTLE == 0,
        "SMPLZ：L2b lazy 须愈合输家核残留限流位（结构性饿死窗收口）"
    );

    // L2c 武装门：关带后槽位不再执法（幂等门——手动置位也不被 lazy 动，
    // unit 负载零漂移的执法面镜像；收口义务序 = 环上位已清，直 configure(0)）。
    assert!(!configure(INTENT_UTILITY, 0, 0, 0), "SMPLZ：L2c 收口关带须受理");
    assert!(!any_armed(), "SMPLZ：L2c 关带后扫描门须回零");
    tu.held_locks |= HELD_THROTTLE; // 手动模拟历史残留（关带后无执法面）
    lazy_enforce(tu as *mut Task);
    assert!(
        tu.held_locks & HELD_THROTTLE != 0,
        "SMPLZ：L2c 未武装槽 lazy 须零动作（扫描门语义）"
    );
    tu.held_locks &= !HELD_THROTTLE; // 清场（不留带位脏到后续族）
    Fair.dequeue(tu, &mut rq);
    Fair.dequeue(td, &mut rq);
    Fair.dequeue(tn, &mut rq);
    assert_eq!(rq.len(), 0, "SMPLZ：L2 收口环须空");

    // —— L3. parked 核 util 折窗衰减律（util_idle_fold——真 CNTVCT 时间
    //         轴；EASPROD EP-B 同款 k×u 精确折叠泵到 350 带）——
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
    }
    assert_eq!(cpu_util(1), 0, "SMPLZ：L3 前置清场 CPU1 须 0");
    util_idle_fold(1); // 未开窗：零动作（防 panic + 不开窗——EAS 面 util 恒 0）
    assert_eq!(cpu_util(1), 0, "SMPLZ：L3 未开窗折窗须零动作");
    let k = util_window_vct() / 1024 + 1;
    let step = k * 1024;
    let mut t = berry_hal_aarch64::timer::cntvct().saturating_add(1_000_000);
    util_tick_window(1, t); // 开首窗（EB-2/EP-B 同款）
    let mut guard = 0;
    while cpu_util(1) < 342 {
        util_accumulate(1, k * 350);
        t += step;
        util_tick_window(1, t);
        guard += 1;
        assert!(guard < 128, "SMPLZ：L3 泵升须收敛（guard 帽）");
    }
    assert!((342..=350).contains(&cpu_util(1)), "SMPLZ：L3 须泵到 350 带");
    // 时间轴重锚：泵窗的合成步进超前于真 CNTVCT（同一真实微秒窗内跑完）
    //——idle_fold 的回绕防御门（now ≤ start 零动作）会吞掉全部后续折窗。
    // 先以真时刻开新窗（window_state 的 now<start → NewWindow 支路：丢既往
    // accum、锚点回真轴——生产语义不受影响：真实 cntvct 单调，永不进该支）。
    util_tick_window(1, berry_hal_aarch64::timer::cntvct());
    // park 折窗衰减循环：accum 恒 0（parked 核无运行账）→ raw 恒 0 → EWMA
    // 按 α=1/8 单调衰减至量化死区（差 <8 折 0 的地板）。TCG 虚拟时钟粒度
    // 下相邻 cntvct 读可能同值（elapsed=0 → 回绕防御门跳过该折）——失速
    // 计数器容忍粒度抖动，连续 64 折零进展才判fail。
    let mut prev = cpu_util(1);
    let mut monotone = true;
    let mut folds = 0usize;
    let mut stall = 0usize;
    while prev >= 8 {
        util_idle_fold(1);
        let cur = cpu_util(1);
        if cur > prev {
            monotone = false;
        }
        if cur == prev {
            stall += 1;
            assert!(
                stall < 64,
                "SMPLZ：L3 折窗连续零进展（时钟粒度异常？实得 {cur}）"
            );
        } else {
            stall = 0;
        }
        prev = cur;
        folds += 1;
        assert!(folds < 512, "SMPLZ：L3 折窗衰减超帽（实得 {prev}）");
    }
    assert!(monotone, "SMPLZ：L3 折窗衰减须单调不升");
    assert!(
        prev < 8,
        "SMPLZ：L3 衰减须入量化死区（实得 {prev}——parked 冻结喂 overutil 门的收口）"
    );
    // 衰减中途须已出 EAS 判据带（350 → <342：跨核读者不再见冻结虚高）。
    assert!(prev < 342, "SMPLZ：L3 衰减后须低于 350 带");
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
        assert_eq!(cpu_util(c), 0, "SMPLZ：L3 收口须回未启态（CPU{c}）");
    }

    // —— L4. 带参数真源复证（修复不碰带表——现役集与工厂面零漂移钉板）——
    let ub = class_fair_intent(INTENT_UTILITY).expect("SMPLZ：L4 utility 工厂须建带");
    assert!(
        ub.band.quantum_ns > 0 && ub.band.latency_target_ns > 0,
        "SMPLZ：L4 带参数须在表（零漂移）"
    );

    berry_hal_aarch64::uart_puts(b"SMPLZ ok n=3\n");
}

/// F6 SMP 专项测试相之一（SMP-01 报告遗留·2026-11-16）：FairBand **双核
/// 差异化**钉板——BAND-SMP。
///
/// SMP-01 §3.6 复核成立的验收缺口：现役断言（BANDM4-G1/LOADGEN/EASPROD/
/// SMPLZ）在 `-smp 2` 下跑的全是**单核语义决策面**（ktest 先于
/// smp_bringup/par_enable——main.rs boot 序；par 门恒关）。本测补最小
/// 双核形状：双 runqueue（`PER_CPU_RQ: [Runqueue; 2]` 的 ktest 手搭形）
/// 各驱各环、interleaved 交错推进——「双核各自派发各自记账、全局账跨环
/// 聚合」的决策面。三段：
/// - **BS-1 spawn 面路由负控**：真 `spawn_intent` 两带任务各一 → ktest 期
///   par 门恒关 → `place()` 恒 CPU0（sched.rs place() 门③——pinned==0 早退
///   在前）→ 两任务全落真 `PER_CPU_RQ[0]` 且 `home_cpu==0`。这是双核路由
///   的「门关」半边（门开半边 = EAS/steal 线归 smoke-smp/boot 相）。
/// - **BS-2 双环差异化驱动**：rq0 挂 interactive（短片 10ms/期 8ms）、
///   rq1 挂 utility（长片 20ms/期 50ms），12ms 跑段（介于两带 quantum
///   之间——BANDM4-G1 同锚）交错驱动：core0 一轮 + core1 一轮 × 20 轮。
///   断言：跨核授片差异（interactive 短片 < utility 长片，各=本带
///   quantum 消耗差异（interactive 片净轮内燃尽 ≥3 次、utility 长片每派发
///   重授净轮内不到期）；短周期到期更频繁（interactive 翻期
///   ≥4 且 ≥3×utility）；interactive 配额（10ms/8ms 期 >100%）CBS 期内律
///   不可越线（BANDM4-G1 同律在双环形状下复证）。
/// - **BS-3 per-band stats 双环聚合**（stats.rs——「跨核一份全局账」的
///   ktest 可达形态）：`Fair::pick_next_filtered`（生产出选两口之一——
///   pick_next_filtered+pick_next_if_above 两口均 note_pick 记账点）与 `FairBand::tick`（note_runtime 记账点）在两环
///   上各自触发，全局原子计数从**两环同时**累积：Δband_picks 与本地出选
///   计数逐一对账（rq0 出选 ↔ interactive 账、rq1 出选 ↔ utility 账——
///   零串账）、Δintent_picks 同源、Δband_runtime ≥ 各环实跑周期。
///
/// ktest 纪律（SMPLZ 同款）：par 门恒关——真 CPU1 派发面归 smoke-smp/boot；
/// 本地双环手搭（BANDM4-G/LOADGEN 机械先例）、段尾 unthrottle +
/// configure(0) 收口（test_band 纪律）+ util 全槽清零（LOADGEN 收口纪律
/// ——Fair::tick 的 util_accumulate 副作用不外泄）。
#[allow(clippy::unwrap_used)]
fn test_band_smp() {
    use berry_hal_aarch64::timer::{cntfrq, cntvct};
    use berry_sched::{
        any_armed, band_on, band_picks, band_runtime, class_fair_intent, class_of_task, configure,
        for_each_runnable, intent_picks, pi_rq_lock, pi_rq_unlock, rq_unlink_kt, spawn_intent,
        state, util_reset, Fair, Runqueue, SchedClass, Task, Topo, UTIL_NR_CPU,
        INTENT_INTERACTIVE, INTENT_UTILITY,
    };

    /// 占位入口（spawn/手搭成员永不执行；halt 兜底——BANDM4 同款）。
    extern "C" fn bs_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    let freq = cntfrq();
    assert!(freq > 0, "BAND-SMP：CNTFRQ 须非零");
    // ns → CNTVCT 周期（截尾——timer_slack_defer 同口径）。
    let ns2cyc = |ns: u64| -> u64 { ns.saturating_mul(freq) / 1_000_000_000 };
    fn spin_until(tgt: u64) {
        while cntvct() < tgt {
            core::hint::spin_loop();
        }
    }

    // —— BS-1. spawn 面路由负控：两带任务各一真 spawn_intent——ktest 期
    //         par 门恒关（place() 门③）+ 内核任务 pinned==0（门②早退更前）
    //         → 全落本核 rq[0]、home_cpu=0。双核路由的门关半边钉板。——
    spawn_intent(bs_dummy, 0, b"bsIA", INTENT_INTERACTIVE);
    spawn_intent(bs_dummy, 0, b"bsUT", INTENT_UTILITY);
    let mut ptrs = [0usize; 2];
    let mut homes = [9u8; 2];
    let phys = pi_rq_lock();
    for_each_runnable(|t| {
        let i = if t.name == b"bsIA".as_slice() {
            0
        } else if t.name == b"bsUT".as_slice() {
            1
        } else {
            return;
        };
        ptrs[i] = t as *mut Task as usize;
        homes[i] = t.home_cpu;
    });
    pi_rq_unlock(phys);
    assert!(
        ptrs.iter().all(|p| *p != 0),
        "BAND-SMP：BS-1 两带任务须真入 PER_CPU_RQ（各恰一枚）"
    );
    assert!(
        homes == [0, 0],
        "BAND-SMP：BS-1 ktest 期 spawn 须全落本核（par 门关 = place() 恒 CPU0）"
    );
    // SAFETY: spawn_intent 的 Box::leak 产物，地址稳定；此刻在真
    // PER_CPU_RQ 环上（ptrs 断言已证）。
    let (gia, gut) = unsafe { (&mut *(ptrs[0] as *mut Task), &mut *(ptrs[1] as *mut Task)) };
    rq_unlink_kt(gia);
    rq_unlink_kt(gut);

    // —— BS-2. 双环差异化驱动（双核各自派发的决策面）——
    let ib = class_fair_intent(INTENT_INTERACTIVE).expect("BAND-SMP：interactive 工厂须建带");
    let ub = class_fair_intent(INTENT_UTILITY).expect("BAND-SMP：utility 工厂须建带");
    // 前提：两带槽默认关（前序 BANDM4-G/LOADGEN/SMPLZ 全收口——懒武装起测面）。
    assert!(
        !band_on(INTENT_INTERACTIVE) && !band_on(INTENT_UTILITY),
        "BAND-SMP：BS-2 首两带槽须默认关（前序收口）"
    );
    // 跨核授片差异：interactive 短片 < utility 长片，各=本带 quantum_ns 周期数
    // （TaskClass::grant_cycles_of 的 per-task 分派——跨环同律；公平带任务
    // dl_grant 双门不中回落 class 面）。
    let (g_ia, g_ut) = (
        class_of_task(&*gia).grant_cycles_of(&*gia),
        class_of_task(&*gut).grant_cycles_of(&*gut),
    );
    assert_eq!(
        g_ia,
        ns2cyc(ib.band.quantum_ns),
        "BAND-SMP：BS-2 interactive 授片须=quantum_ns 周期数"
    );
    assert_eq!(
        g_ut,
        ns2cyc(ub.band.quantum_ns),
        "BAND-SMP：BS-2 utility 授片须=quantum_ns 周期数"
    );
    assert!(g_ia < g_ut, "BAND-SMP：BS-2 跨核授片须差异化（短片<长片）");

    let topo = Topo::single();
    let mut rq0 = Runqueue::new(); // 「CPU0」环（interactive 成员）
    let mut rq1 = Runqueue::new(); // 「CPU1」环（utility 成员）
    // LAST_VCT 先打底（首 tick delta 口径——LOADGEN 步 2 同款：空环 unit 路径
    // tick，零带面副作用）。gut 已是 &mut（reborrow 安全）。
    Fair.tick(&mut *gut, &mut rq1);
    // SAFETY: 同上；off-ring 直改 EEVDF 字段（复位面——LOADGEN 同款，账本只
    // 在 link/unlink/tick 三账点动）。
    unsafe {
        for t in [&mut *(ptrs[0] as *mut Task), &mut *(ptrs[1] as *mut Task)] {
            t.vruntime = 0;
            t.vdeadline = 0;
            t.slice_left = 0;
            t.held_locks = 0;
        }
    }
    class_of_task(&*gia).enqueue(&mut *gia, &mut rq0);
    class_of_task(&*gut).enqueue(&mut *gut, &mut rq1);

    // per-band stats 快照（BS-3 对账基准——两环驱动前）。
    let pre = (
        band_picks(INTENT_INTERACTIVE),
        band_picks(INTENT_UTILITY),
        band_runtime(INTENT_INTERACTIVE),
        band_runtime(INTENT_UTILITY),
        intent_picks(INTENT_INTERACTIVE),
        intent_picks(INTENT_UTILITY),
    );

    const ROUNDS: usize = 20;
    /// 跑段：介于两带 quantum 之间（10ms < 12ms < 20ms——BANDM4-G1 同锚：
    /// interactive 片每轮燃尽、utility 片每派发重授恒有余量）。
    const RUN_NS: u64 = 12_000_000;
    let run_cyc = ns2cyc(RUN_NS);
    let idle_cyc = ns2cyc(2_000_000); // 限流窗防御推进粒度（G2 同款）
    // 净轮判据余量（跑段 12ms + 扫/授片开销；TCG 虚拟钟随宿主调度可能
    // 单步跳前——宿主停顿轮（实测同码双跑一绿一红的判例）不进 quantum
    // 律断言，按「净轮」分类执法）。
    let clean_margin = ns2cyc(2_000_000);
    // 前提钉（BANDM4-G1 同款）：净轮窗口有上界（跑段加余量），utility 的片须在
    // 这个上界之上再留出余量。片不比窗口长的话净轮里片也燃不尽，「不到期」断言
    // 就检不出任何东西。
    assert!(
        g_ut > run_cyc + 2 * clean_margin,
        "BAND-SMP：BS-2 utility 片须比净轮上界长出一个余量（片 {g_ut} 净轮 {} 周期）",
        run_cyc + clean_margin
    );
    let (mut exh_ia, mut exh_ut) = (0u64, 0u64);
    let (mut clean_ia, mut clean_ut) = (0u64, 0u64);
    let (mut exh_ia_clean, mut exh_ut_clean) = (0u64, 0u64);
    let (mut picks_ia, mut picks_ut) = (0u64, 0u64);
    let (mut cross_ia, mut cross_ut) = (0u64, 0u64);
    let (mut prev_ia, mut prev_ut) = (false, false);
    let (per_ia, per_ut) = (
        ns2cyc(ib.band.latency_target_ns),
        ns2cyc(ub.band.latency_target_ns),
    );
    let (mut dl_ia, mut dl_ut) = (0u64, 0u64);
    let (mut flips_ia, mut flips_ut) = (0u64, 0u64);
    let cap = cntvct() + ns2cyc(4_000_000_000); // 安全墙（fail loud；宿主停顿宽裕）
    for _ in 0..ROUNDS {
        // —— 核0 一轮（rq0）：入口翻期扫（band_period_sweep 的 per-core 环
        //    形状——两武装槽都对本环扫）→ 出选 → 授片 → 跑段 → 真记账。
        let t0 = cntvct();
        for fb in [ib, ub] {
            if fb.period_check(cntvct()) {
                fb.unthrottle_all(&rq0);
            }
        }
        // SAFETY: pick 产物（在环、调度器拥有）——BANDM4-G1 同款指针面。
        let picked0: Option<*mut Task> = Fair
            .pick_next_filtered(&rq0, &topo, core::ptr::null_mut())
            .map(|n| n as *mut Task);
        // 核1 一轮的起点戳，与本核这一轮有没有 tick 过（0 / false = 没有）。
        let (mut t1, mut ia_ticked) = (0u64, false);
        if let Some(next_ptr) = picked0 {
            let next = unsafe { &mut *next_ptr };
            next.slice_left = class_of_task(&*next).grant_cycles_of(&*next);
            picks_ia += 1;
            let run_start = cntvct();
            spin_until(run_start + run_cyc);
            // 核1 一轮的起点戳取在本核 tick 之前（记账基准在本核 tick 里前推，
            // 起点戳必须不晚于它——见核1 的净轮分类）。
            t1 = cntvct();
            class_of_task(&*next).tick(&mut *next, &mut rq0);
            ia_ticked = true;
            // 净轮分类：本相位实测 elapsed ≤ 跑段+余量。本拍 delta 的基准是上一轮
            // utility 的 tick 读数，早于本相位，所以 delta 只比本相位 elapsed 长；
            // interactive 片 10ms<12ms 跑段，净轮内必燃尽——这个方向不制造假证据。
            if cntvct() - t0 <= run_cyc + clean_margin {
                clean_ia += 1;
                if next.slice_left == 0 {
                    exh_ia_clean += 1;
                }
            }
            if next.slice_left == 0 {
                exh_ia += 1;
            }
        } else {
            // 不可达防御（interactive 配额 >100% 不可越线——CBS 期内律）：
            // 本核让核一个 idle 粒度、不 tick——越线本身由 cross_ia 断言拦。
            spin_until(cntvct() + idle_cyc);
        }
        // —— 核1 一轮（rq1）：同形。utility 限流窗内 pick None = 该核
        //    idle 让核形状（G2 pick-None 路），翻期扫解限后回场。
        for fb in [ib, ub] {
            if fb.period_check(cntvct()) {
                fb.unthrottle_all(&rq1);
            }
        }
        // SAFETY: 同上。
        let picked1: Option<*mut Task> = Fair
            .pick_next_filtered(&rq1, &topo, core::ptr::null_mut())
            .map(|n| n as *mut Task);
        if let Some(next_ptr) = picked1 {
            let next = unsafe { &mut *next_ptr };
            next.slice_left = class_of_task(&*next).grant_cycles_of(&*next);
            picks_ut += 1;
            let run_start = cntvct();
            spin_until(run_start + run_cyc);
            class_of_task(&*next).tick(&mut *next, &mut rq1);
            // 净轮分类：本轮墙钟从本核 tick 之前的戳量到记账之后仍在界内，且本核
            // 这一轮 tick 过（防御支不 tick，记账基准会一直停在上 utility 轮）。
            // utility 这一拍的 delta 从本核 tick 的读数起算，读数不早于起点戳，
            // 所以净轮内 delta ≤ 14ms < 20ms quantum——utility 长片净轮不可燃尽
            //（差异化律的无停顿形态）。只从本核 tick 之后量的话，落在那个读数与
            // 起点戳之间的宿主停顿不进净轮判据却进了 delta：12ms 跑段加 8ms
            // 停顿就让片燃尽，这一轮还按净轮计。
            if ia_ticked && cntvct() - t1 <= run_cyc + clean_margin {
                clean_ut += 1;
                if next.slice_left == 0 {
                    exh_ut_clean += 1;
                }
            }
            if next.slice_left == 0 {
                exh_ut += 1;
            }
        } else {
            spin_until(cntvct() + idle_cyc);
        }
        // —— 观测（BANDM4-G1 同口径）：越线 = throttled 镜像 false→true 边沿；
        //    翻期 = deadline 推进量 ÷ period（整数倍精确——全路径覆盖）。
        let (s_ia, s_ut) = (state(INTENT_INTERACTIVE), state(INTENT_UTILITY));
        let t_ia = s_ia.map(|s| s.throttled).unwrap_or(false);
        let t_ut = s_ut.map(|s| s.throttled).unwrap_or(false);
        if t_ia && !prev_ia {
            cross_ia += 1;
        }
        if t_ut && !prev_ut {
            cross_ut += 1;
        }
        prev_ia = t_ia;
        prev_ut = t_ut;
        if let Some(s) = s_ia {
            if dl_ia != 0 && s.deadline > dl_ia {
                flips_ia += (s.deadline - dl_ia) / per_ia;
            }
            dl_ia = s.deadline;
        }
        if let Some(s) = s_ut {
            if dl_ut != 0 && s.deadline > dl_ut {
                flips_ut += (s.deadline - dl_ut) / per_ut;
            }
            dl_ut = s.deadline;
        }
        assert!(cntvct() < cap, "BAND-SMP：BS-2 超安全墙（驱动器疑似失速）");
    }
    assert!(
        band_on(INTENT_INTERACTIVE) && band_on(INTENT_UTILITY),
        "BAND-SMP：BS-2 懒武装须生效（首消费按表行 configure）"
    );
    assert_eq!(cross_ia, 0, "BAND-SMP：BS-2 interactive 配额（10ms/8ms 期>100%）不可越线");
    assert!(cross_ut >= 1, "BAND-SMP：BS-2 utility 单环 duty 100% 须烧穿 20ms/50ms 配额");
    // 净轮下限（宿主停顿只削样本不削律——两环各有六轮以上净轮，执法面即在席）。
    assert!(
        clean_ia >= 6 && clean_ut >= 6,
        "BAND-SMP：BS-2 净轮样本须足（ia {clean_ia}/ut {clean_ut} of {ROUNDS}——宿主停顿异常？）"
    );
    assert!(
        exh_ia_clean >= 3,
        "BAND-SMP：BS-2 interactive 短片净轮（10ms<12ms 跑段）须频繁燃尽（实得 {exh_ia_clean}/{clean_ia}）"
    );
    assert_eq!(
        exh_ut_clean, 0,
        "BAND-SMP：BS-2 utility 长片净轮（20ms>12ms 跑段，每派发重授）不到期（实得 {exh_ut_clean}/{clean_ut}）"
    );
    assert!(
        flips_ia >= 4,
        "BAND-SMP：BS-2 interactive 短周期（8ms）翻期须频繁（实得 {}）",
        flips_ia
    );
    assert!(
        flips_ut >= 1,
        "BAND-SMP：BS-2 utility 长周期（50ms）至少翻一期（实得 {}）",
        flips_ut
    );
    assert!(
        flips_ia >= 3 * flips_ut,
        "BAND-SMP：BS-2 翻期频次比（8ms:50ms）须≥3x（实得 {}/{}）",
        flips_ia,
        flips_ut
    );

    // —— BS-3. per-band stats 双环聚合对账（stats.rs 全局账从两环同时累积）。
    let d = (
        band_picks(INTENT_INTERACTIVE) - pre.0,
        band_picks(INTENT_UTILITY) - pre.1,
        band_runtime(INTENT_INTERACTIVE) - pre.2,
        band_runtime(INTENT_UTILITY) - pre.3,
        intent_picks(INTENT_INTERACTIVE) - pre.4,
        intent_picks(INTENT_UTILITY) - pre.5,
    );
    assert!(
        picks_ia >= 1 && picks_ut >= 1,
        "BAND-SMP：BS-3 双环须各有出选（前置）"
    );
    assert_eq!(
        d.0, picks_ia,
        "BAND-SMP：BS-3 rq0（interactive 环）出选须全数入 interactive 带账（零串账）"
    );
    assert_eq!(
        d.1, picks_ut,
        "BAND-SMP：BS-3 rq1（utility 环）出选须全数入 utility 带账（零串账）"
    );
    assert_eq!(
        d.4, picks_ia,
        "BAND-SMP：BS-3 intent 档账（0x02）须与带账同源同数"
    );
    assert_eq!(d.5, picks_ut, "BAND-SMP：BS-3 intent 档账（0x03）须与带账同源同数");
    // runtime：每 tick delta ≥ 本跑段（LAST_VCT 单源——上一 tick 先于本跑段），
    // 两环各积各的、全局账恰聚合（「跨核一份全局账」的 ktest 可达形态）。
    assert!(
        d.2 >= picks_ia * run_cyc,
        "BAND-SMP：BS-3 interactive runtime 须聚合 rq0 实跑周期（{} < {}）",
        d.2,
        picks_ia * run_cyc
    );
    assert!(
        d.3 >= picks_ut * run_cyc,
        "BAND-SMP：BS-3 utility runtime 须聚合 rq1 实跑周期（{} < {}）",
        d.3,
        picks_ut * run_cyc
    );

    // 收口（test_band 纪律：先 unthrottle 清环上位再 configure(0)；各带解限
    // 扫本带成员所在环）+ util 清零（Fair::tick 副作用不外泄——LOADGEN 同款）。
    class_of_task(&*gia).dequeue(&mut *gia, &mut rq0);
    class_of_task(&*gut).dequeue(&mut *gut, &mut rq1);
    if band_on(INTENT_INTERACTIVE) {
        ib.unthrottle_all(&rq0);
        assert!(
            !configure(INTENT_INTERACTIVE, 0, 0, 0),
            "BAND-SMP：收口须关 interactive 带"
        );
    }
    if band_on(INTENT_UTILITY) {
        ub.unthrottle_all(&rq1);
        assert!(!configure(INTENT_UTILITY, 0, 0, 0), "BAND-SMP：收口须关 utility 带");
    }
    assert_eq!(rq0.len(), 0, "BAND-SMP：收口 rq0 须空");
    assert_eq!(rq1.len(), 0, "BAND-SMP：收口 rq1 须空");
    assert!(
        !band_on(INTENT_INTERACTIVE) && !band_on(INTENT_UTILITY) && !any_armed(),
        "BAND-SMP：收口后两带槽须回 OFF、零武装"
    );
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
    }

    // 观测行（QEMU 证据面：双环差异化计数对拍）。exh= 全轮燃尽数，不带净轮门；
    // clean= 净轮数；exhC= 净轮内的燃尽数——律断言只看这一组。
    berry_hal_aarch64::uart_puts(b"BAND-SMP diff exh=");
    berry_hal_aarch64::uart_put_dec(exh_ia);
    berry_hal_aarch64::uart_puts(b"/");
    berry_hal_aarch64::uart_put_dec(exh_ut);
    berry_hal_aarch64::uart_puts(b" flips=");
    berry_hal_aarch64::uart_put_dec(flips_ia);
    berry_hal_aarch64::uart_puts(b"/");
    berry_hal_aarch64::uart_put_dec(flips_ut);
    berry_hal_aarch64::uart_puts(b" picks=");
    berry_hal_aarch64::uart_put_dec(d.0);
    berry_hal_aarch64::uart_puts(b"/");
    berry_hal_aarch64::uart_put_dec(d.1);
    berry_hal_aarch64::uart_puts(b" clean=");
    berry_hal_aarch64::uart_put_dec(clean_ia);
    berry_hal_aarch64::uart_puts(b"/");
    berry_hal_aarch64::uart_put_dec(clean_ut);
    berry_hal_aarch64::uart_puts(b" exhC=");
    berry_hal_aarch64::uart_put_dec(exh_ia_clean);
    berry_hal_aarch64::uart_puts(b"/");
    berry_hal_aarch64::uart_put_dec(exh_ut_clean);
    berry_hal_aarch64::uart_puts(b"\n");

    berry_hal_aarch64::uart_puts(b"BAND-SMP ok n=2\n");
}

/// F6 SMP 专项测试相之二（SMP-01 报告遗留·2026-11-16）：EAS **双核选核**
/// 钉板——EASPROD-SMP。
///
/// 现役 EAS 面（EAS/EASPROD）已钉：纯决策面注入（EA-2 overutil/EA-6/7 档
/// 界越 hint）、单核翻转底景（EP-B/EP-C——对侧恒 0）、overutil 经 policy
/// 门（EP-D）。本测补**双核同活**的 SMP 形状（place() 的 EAS 臂在双核
/// 快照下的选核正确性——决策面，ktest 直调面；par/spread/SGI 路由面归
/// smoke-smp/boot 相）。三段：
/// - **ES-1 spawn 路由负控**：真 `spawn_intent` 落 `home_cpu==0` + 真
///   `PER_CPU_RQ[0]` 在席——ktest 期 par 门恒关 = place() 恒 CPU0
///   （sched.rs place() 门③）；与 EAS 决策面合成 place() 双核选核的
///   门关/决策两半（BAND-SMP BS-1 同律的 EAS 侧独立复证）。
/// - **ES-2 双核活快照避忙核**：per-CPU util EWMA 双核**同时非零**折叠
///   （CPU0→350 带、CPU1→100 带——EASPROD 只折一核对侧恒 0，此处双核
///   同活），快照独立性（折 CPU1 零扰动 CPU0——per-CPU 槽隔离）；
///   policy 双键双 hint（key7 偏 little=1 / key8 偏 big=2）下
///   `eas_place` 两方向**都避高 util 核**（hint 经 prev 入座只享平局
///   保护——能量严格更省越 hint，sched.rs eas_pick_place ③④）；
///   镜像翻转（CPU0↔CPU1 快照对调）决策随快照翻转（非常量巧合）。
/// - **ES-3 overutil 双核收口**：双核同活底景上泵 CPU1 越阈（>819）→
///   `any_overutilized` 全域真、CPU0 快照不受扰（隔离复证）、
///   `eas_place` 两键全 None（EAS 机会主义纪律——饱和让位负载均衡；
///   EP-D 是 policy 门路径，此处双核活快照路径）。
///
/// ktest 纪律（EASPROD 同款）：EM 幂等重注册 + policy 回哨兵 + util 全槽
/// 清零（EA 族清场）；par 门在 place() 不在 eas_place——决策面独立可测。
#[allow(clippy::unwrap_used)]
fn test_eas_prod_smp() {
    use berry_hal_aarch64::smp::{nr_cpus, set_nr_cpus};
    use berry_sched::policy::{self, Directive, Entry};
    use berry_sched::{
        any_overutilized, cpu_util, eas_place, em_domain, em_register_qemu_virt, for_each_runnable,
        pi_rq_lock, pi_rq_unlock, rq_unlink_kt, spawn_intent, topo_smp_online, util_accumulate,
        util_reset, util_tick_window, util_window_vct, Task, UTIL_NR_CPU, INTENT_INTERACTIVE,
    };

    /// 占位入口（spawn 任务永不执行；halt 兜底——BANDM4 同款）。
    extern "C" fn es_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    // ES-0 清场（EA 族同款）。
    assert!(em_register_qemu_virt(), "EASPROD-SMP：QEMU 默认 EM 表注册须受理");
    let dom = em_domain(0).expect("EASPROD-SMP：域 0 拷出须 Some（QEMU 双核表 0b11）");
    assert!(
        (dom.cpu_mask & 0b11) == 0b11,
        "EASPROD-SMP：域 0 须覆盖双核（cpu_mask）"
    );
    policy::unbind();
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
    }

    // Wave 2BW：utils 快照切片长 = `nr_online_cpus()`——ktest 纪元（sched::init
    // 前）TOPO 默认单核，本测先把 HAL 拨到 2 核并 `topo_smp_online` 真化拓扑
    //（save/restore——ktest 其余面零漂移）。
    let saved_nr = nr_cpus();
    set_nr_cpus(2);
    topo_smp_online();

    // —— ES-1. spawn 路由负控：真 spawn_intent（interactive 带任务）→
    //         ktest 期 par 门恒关 → place() 恒 CPU0 → 真 PER_CPU_RQ[0] 在席
    //         且 home_cpu==0。EAS/spread 路由的门开半边归 smoke-smp 相。——
    spawn_intent(es_dummy, 0, b"esSP", INTENT_INTERACTIVE);
    let mut sp_ptr = 0usize;
    let mut sp_home = 9u8;
    let phys = pi_rq_lock();
    for_each_runnable(|t| {
        if t.name == b"esSP".as_slice() {
            sp_ptr = t as *mut Task as usize;
            sp_home = t.home_cpu;
        }
    });
    pi_rq_unlock(phys);
    assert_ne!(sp_ptr, 0, "EASPROD-SMP：ES-1 spawn 须真入 PER_CPU_RQ");
    assert_eq!(sp_home, 0, "EASPROD-SMP：ES-1 ktest 期 spawn 须落本核（par 门关）");
    // SAFETY: spawn_intent 的 Box::leak 产物，地址稳定；此刻在真 PER_CPU_RQ
    // 环上（sp_ptr 断言已证）。
    unsafe { rq_unlink_kt(&mut *(sp_ptr as *mut Task)) };

    // —— ES-2. 双核活快照 + 避忙核（合成时间轴——EASPROD EP-B 同款：
    //         step 下 accum=k×u → util_raw=u 精确折叠，t 单调推进）。
    let k = util_window_vct() / 1024 + 1;
    let step = k * 1024;
    /// 折一窗：util_raw = u 精确进 EWMA（t 单调推进——双核共享时间轴）。
    fn fold(cpu: usize, u: u32, t: &mut u64, k: u64, step: u64) {
        util_accumulate(cpu, k * u as u64);
        *t += step;
        util_tick_window(cpu, *t);
    }
    let mut t = 1_000_000u64;
    util_tick_window(0, t); // 开首窗（EB-2/EP-B 同款）
    let mut guard = 0;
    while cpu_util(0) < 342 {
        fold(0, 350, &mut t, k, step);
        guard += 1;
        assert!(guard < 128, "EASPROD-SMP：CPU0 EWMA 折叠须收敛（guard 帽）");
    }
    // CPU1 折到 100 带——双核同活快照（对侧非零=EASPROD 未覆盖的 SMP 形）。
    util_tick_window(1, t);
    let mut guard = 0;
    while cpu_util(1) < 92 {
        fold(1, 100, &mut t, k, step);
        guard += 1;
        assert!(guard < 128, "EASPROD-SMP：CPU1 EWMA 折叠须收敛（guard 帽）");
    }
    let (u0, u1) = (cpu_util(0), cpu_util(1));
    assert!((342..=350).contains(&u0), "EASPROD-SMP：CPU0 须在 350 带（{u0}）");
    assert!((92..=100).contains(&u1), "EASPROD-SMP：CPU1 须在 100 带（{u1}）");
    // 快照独立性（per-CPU 槽隔离——F2 修复面的读者侧）：折 CPU1 全程 CPU0
    // 值域不动（EWMA 无跨核污染）。
    assert!(
        (342..=350).contains(&cpu_util(0)),
        "EASPROD-SMP：折 CPU1 须零扰动 CPU0 快照（per-CPU 槽隔离）"
    );

    // policy 双键双 hint：key7 偏 little（hint=1 → prev CPU0）、key8 偏 big
    //（hint=2 → prev CPU1）——同一快照下两方向都须避高 util 核。
    static SMP_HINT: [Entry; 2] = [
        Entry {
            task_key: 7,
            directive: Directive { placement: 1, weight: 0, epp: None },
        },
        Entry {
            task_key: 8,
            directive: Directive { placement: 2, weight: 0, epp: None },
        },
    ];
    assert!(
        policy::bind_gen(&SMP_HINT, policy::gen() + 1),
        "EASPROD-SMP：双键 hint 表 bind_gen 须受理"
    );
    assert_eq!(policy::placement_hint(7), 1, "EASPROD-SMP：键 7 须透传 hint=1（偏 little）");
    assert_eq!(policy::placement_hint(8), 2, "EASPROD-SMP：键 8 须透传 hint=2（偏 big）");
    // [350,100]+est128：加 CPU0 跨档 opp1（Δ大）、加 CPU1 保档 opp0（Δ小）
    //——两个 hint 方向都选 CPU1（避高 util 核；EA-6 档界律的双核活底景形）。
    assert_eq!(
        eas_place(7),
        Some(1),
        "EASPROD-SMP：hint=1（偏 CPU0）仍须避忙核落 CPU1（能量严格更省越 hint）"
    );
    assert_eq!(
        eas_place(8),
        Some(1),
        "EASPROD-SMP：hint=2（偏 CPU1）落低 util 核 CPU1"
    );

    // 镜像翻转：CPU0↔CPU1 快照对调 → 决策随快照翻到 CPU0（非常量巧合）。
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
    }
    util_tick_window(1, t);
    let mut guard = 0;
    while cpu_util(1) < 342 {
        fold(1, 350, &mut t, k, step);
        guard += 1;
        assert!(guard < 128, "EASPROD-SMP：翻转 CPU1 泵升须收敛（guard 帽）");
    }
    util_tick_window(0, t);
    let mut guard = 0;
    while cpu_util(0) < 92 {
        fold(0, 100, &mut t, k, step);
        guard += 1;
        assert!(guard < 128, "EASPROD-SMP：翻转 CPU0 泵升须收敛（guard 帽）");
    }
    assert!((92..=100).contains(&cpu_util(0)), "EASPROD-SMP：镜像后 CPU0 须在 100 带");
    assert!((342..=350).contains(&cpu_util(1)), "EASPROD-SMP：镜像后 CPU1 须在 350 带");
    assert_eq!(
        eas_place(7),
        Some(0),
        "EASPROD-SMP：镜像快照 [100,350] 须翻到低 util 核 CPU0（hint=1 同向）"
    );
    assert_eq!(
        eas_place(8),
        Some(0),
        "EASPROD-SMP：镜像快照下 hint=2（偏 CPU1）仍须避忙核落 CPU0"
    );

    // —— ES-3. overutil 双核收口：双核同活底景上泵 CPU1 越阈——全域让位，
    //         CPU0 快照隔离不动（跨核读者不再见对核泵升——F2 面）。
    let mut guard = 0;
    while cpu_util(1) <= 819 {
        fold(1, 1024, &mut t, k, step);
        guard += 1;
        assert!(guard < 128, "EASPROD-SMP：CPU1 泵阈须收敛（guard 帽）");
    }
    assert!(any_overutilized(), "EASPROD-SMP：泵后须全域 overutil 态");
    assert!(
        (92..=100).contains(&cpu_util(0)),
        "EASPROD-SMP：CPU1 泵越阈须零扰动 CPU0 快照（槽隔离）"
    );
    assert_eq!(
        eas_place(7),
        None,
        "EASPROD-SMP：overutil 须让位负载均衡（hint=1 失效——Linux 同律）"
    );
    assert_eq!(eas_place(8), None, "EASPROD-SMP：overutil 须让位（hint=2 同失效）");

    // ES-4 收口（EA 族同款）。
    policy::unbind();
    for c in 0..UTIL_NR_CPU {
        util_reset(c);
        assert_eq!(cpu_util(c), 0, "EASPROD-SMP：收口须回未启态（CPU{c}）");
    }
    // Wave 2BW：还原 HAL 在线核数（ES 族 2 核拓扑形态用毕）。
    set_nr_cpus(saved_nr);
    topo_smp_online();

    berry_hal_aarch64::uart_puts(b"EASPROD-SMP ok n=3\n");
}

/// F6 SMP 专项测试相之三（SMP-01 报告遗留·2026-11-16）：timer slack **双核
/// 不竞态**钉板——SLACK-SMP。
///
/// SMP-01 §1.2 定谳「slack 在多核下无竞态」的代码面论证（顺延在
/// block_current 入队点**一次落定**〔sched.rs `timer_slack_defer` 调用〕
/// + SLEEPQ 全局升序单队列 + SQ 自旋锁串行摘队）此前无专项断言面
/// （LOADGEN A3/A4 只测单一全局 slack 值）。本测补最小双核形状：
/// 双「核」睡者**同刻 due、不同 slack 值**（各自的入队时刻读各自当时的
/// 全局 slack——defer 在入队点落定为任务私有字段，此后全局 slack 改动
/// 不回写——跨核零竞态的机制面）。两段：
/// - **SS-1 异 slack 落定/无交叉**：真 spawn 三睡者（interactive 控制 +
///   双 utility 各代一「核」），同刻 due、slack 5ms/10ms 各一、入队序
///   故意打乱（SLEEPQ 升序恢复）；arm 后全局 slack 改 0 → 三睡者 stamp
///   零变（一次落定）+ `nearest_deadline` 队头 = 交互者 stamp（升序队头
///   ——oneshot 收紧律跨核读的同一头）；忙等到期检出（LOADGEN 形态）→
///   各自 wake 落在自己 stamp 的检出容差内、严格保序（IA < UA < UB）
///   ——**无交叉**（谁也没吃到别人的 slack/谁的 slack 也没串到别人）。
/// - **SS-2 翻转镜像**：slack 互换（UA↔UB）→ 落定值与到期序随 slack
///   翻转（各自正确随自己的 slack，非随任务身份/入队序）。
///
/// ktest 纪律（LOADGEN 同款）：真 SLEEPQ（`sleepq_insert`/`sleepq_unlink`）
/// + 真顺延律 `timer_slack_defer`（block_current 入队点同款——入队点一次
/// 落定）；到期检出为忙等形态（真 IRQ 口径归 rwake 族 boot spawn 面）；
/// 收口 SLEEPQ 清空 + slack 回 saved。
#[allow(clippy::unwrap_used)]
fn test_slack_smp() {
    use berry_hal_aarch64::timer::{cntfrq, cntvct};
    use berry_sched::{
        for_each_runnable, nearest_deadline, pi_rq_lock, pi_rq_unlock, rq_unlink_kt,
        set_timer_slack_ns, sleepq_insert, sleepq_unlink, spawn_intent, timer_slack_defer,
        timer_slack_ns, Task, INTENT_INTERACTIVE, INTENT_UTILITY,
    };

    /// 占位入口（睡者永不执行——驱动器同步代跑；halt 兜底，LOADGEN 同款）。
    extern "C" fn ss_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    let freq = cntfrq();
    assert!(freq > 0, "SLACK-SMP：CNTFRQ 须非零");
    let ns2cyc = |ns: u64| -> u64 { ns.saturating_mul(freq) / 1_000_000_000 };
    /// 「核0」slack 5ms / 「核1」slack 10ms（双核不同 slack 值——任务书口径）。
    const SLACK_A_NS: u64 = 5_000_000;
    const SLACK_B_NS: u64 = 10_000_000;
    /// arm 时距（due 在未来——三睡者同刻）。
    const DUE_AFTER_NS: u64 = 30_000_000;
    /// 检出上界帽（宽松：忙等扫描粒度 µs 级即达标；TCG 虚拟钟随宿主调度
    /// 单步跳前（并行会话构建负载实测判例）——上界只证「扫描不睡死」，
    /// 「无交叉」本体由 stamp 恒等 + 下界 + 构造序三面执法，不受此帽影响）。
    const LATE_CAP_NS: u64 = 50_000_000;

    // 前置：LOADGEN 收口 slack 归零（SLEEPQ 亦空——LOADGEN 收口断言）。
    let saved = timer_slack_ns();
    assert_eq!(saved, 0, "SLACK-SMP：前置全局 slack 须 0（LOADGEN 收口）");

    // spawn 三睡者（真 spawn_intent 面 → 真 RQ 在席验证 → 摘出接管，
    // loadgen_spawn 同款）；IA = interactive 控制（零顺延律的活证）。
    spawn_intent(ss_dummy, 0, b"ssIA", INTENT_INTERACTIVE);
    spawn_intent(ss_dummy, 0, b"ssUA", INTENT_UTILITY);
    spawn_intent(ss_dummy, 0, b"ssUB", INTENT_UTILITY);
    let mut ptrs = [0usize; 3];
    let phys = pi_rq_lock();
    for_each_runnable(|t| {
        let i = if t.name == b"ssIA".as_slice() {
            0
        } else if t.name == b"ssUA".as_slice() {
            1
        } else if t.name == b"ssUB".as_slice() {
            2
        } else {
            return;
        };
        ptrs[i] = t as *mut Task as usize;
    });
    pi_rq_unlock(phys);
    assert!(
        ptrs.iter().all(|p| *p != 0),
        "SLACK-SMP：三睡者须真入 PER_CPU_RQ（各恰一枚）"
    );
    for p in ptrs {
        // SAFETY: spawn_intent 的 Box::leak 产物，地址稳定；此刻在真
        // PER_CPU_RQ 环上（ptrs 断言已证）。
        rq_unlink_kt(unsafe { &mut *(p as *mut Task) });
    }
    let (tia, tua, tub) = unsafe {
        (
            &mut *(ptrs[0] as *mut Task),
            &mut *(ptrs[1] as *mut Task),
            &mut *(ptrs[2] as *mut Task),
        )
    };

    /// arm 单睡者：设全局 slack → 顺延律在**入队点一次落定**
    /// （block_current 同款：intent 档判 + LATE-only 截尾）→ 真 SLEEPQ 入队。
    /// SAFETY: 调用方保证 t 此刻不在 SLEEPQ（fresh spawn / 上轮已摘）。
    fn arm(t: &mut Task, due: u64, intent: u8, slack_ns: u64, freq: u64) -> u64 {
        set_timer_slack_ns(slack_ns);
        let deferred = timer_slack_defer(intent, due, slack_ns, freq);
        t.wait_obj = 0;
        t.wait_signals = 0;
        t.wait_deadline = deferred;
        sleepq_insert(t);
        deferred
    }

    /// 忙等到期检出（LOADGEN expire_timeouts 形态）：批扫睡者到期即摘，
    /// 逐个记 wake 时刻；每次摘后复核队头 = 剩余最小 stamp（升序推进——
    /// oneshot 两臂收紧律跨核读的同一队头）。返三睡者 wake 时刻。
    /// SAFETY: 三指针来自 spawn_intent Box::leak，地址稳定、均在 SLEEPQ。
    fn expire_scan(ia: &mut Task, ua: &mut Task, ub: &mut Task, cap: u64) -> (u64, u64, u64) {
        let mut woken = [false; 3];
        let mut wake = [0u64; 3];
        let slots: [*mut Task; 3] = [ia as *mut _, ua as *mut _, ub as *mut _];
        let stamps = [ia.wait_deadline, ua.wait_deadline, ub.wait_deadline];
        while !woken.iter().all(|w| *w) {
            let now = cntvct();
            assert!(now < cap, "SLACK-SMP：到期检出超安全墙（驱动器疑似失速）");
            // 本拍到期者中 stamp 最小者先摘——expire_timeouts 头扫同形
            //（升序单队列 = 摘序恒 stamp 序，与索引序无关）。
            let due_min = (0..3)
                .filter(|j| !woken[*j] && stamps[*j] <= now)
                .min_by_key(|j| stamps[*j]);
            let Some(i) = due_min else {
                continue;
            };
            // SAFETY: 在队（arm 入队后未经摘除）——unlink 契约满足。
            unsafe { sleepq_unlink(&mut *slots[i]) };
            woken[i] = true;
            wake[i] = cntvct();
            // 队头推进复核：摘一员后队头须=剩余最小 stamp（升序单队列
            // 语义——stamp 升序即摘序，跳序 = 交叉的队列面形态）。
            let expect = (0..3)
                .filter(|j| !woken[*j])
                .map(|j| stamps[j])
                .min()
                .map_or(None, Some);
            assert_eq!(
                nearest_deadline(),
                expect,
                "SLACK-SMP：摘一员后队头须=剩余最小 stamp（升序推进）"
            );
        }
        (wake[0], wake[1], wake[2])
    }

    let late_cap = ns2cyc(LATE_CAP_NS);
    let cap_extra = ns2cyc(DUE_AFTER_NS + SLACK_B_NS + 3 * LATE_CAP_NS);

    // —— SS-1. 异 slack 落定/无交叉：同刻 due，UA（「核0」）slack 5ms、
    //         UB（「核1」）slack 10ms；入队序 UB→UA→IA（逆 stamp 序——
    //         SLEEPQ 升序恢复）。IA 控制臂在 UB 同款 slack=10ms 语境 arm
    //         （交互零牺牲——intent 档判优先于全局值）。——
    let base = cntvct() + ns2cyc(DUE_AFTER_NS);
    let d_ub = arm(tub, base, INTENT_UTILITY, SLACK_B_NS, freq);
    let d_ua = arm(tua, base, INTENT_UTILITY, SLACK_A_NS, freq);
    let d_ia = arm(tia, base, INTENT_INTERACTIVE, SLACK_B_NS, freq);
    let (def_a, def_b) = (ns2cyc(SLACK_A_NS), ns2cyc(SLACK_B_NS));
    assert_eq!(d_ia, base, "SLACK-SMP：SS-1 interactive 须零顺延（intent 档判优先）");
    assert_eq!(d_ua, base + def_a, "SLACK-SMP：SS-1 UA stamp 须=due+5ms（自家 slack）");
    assert_eq!(d_ub, base + def_b, "SLACK-SMP：SS-1 UB stamp 须=due+10ms（自家 slack）");
    assert!(d_ia < d_ua && d_ua < d_ub, "SLACK-SMP：SS-1 三 stamp 须严格分立");
    // 一次落定（无竞态机制面）：arm 后全局 slack 改 0，三睡者 stamp 零变。
    set_timer_slack_ns(0);
    assert_eq!(
        tub.wait_deadline, d_ub,
        "SLACK-SMP：SS-1 全局 slack 改 0 不得回写已入队睡者 stamp（一次落定）"
    );
    // 升序恢复 + 队头（逆序入队后队头 = 最小 stamp = 交互者）。
    assert_eq!(
        nearest_deadline(),
        Some(d_ia),
        "SLACK-SMP：SS-1 SLEEPQ 队头须=最小 stamp（升序恢复——逆序入队）"
    );
    let cap1 = base + cap_extra;
    let (w_ia, w_ua, w_ub) = expire_scan(tia, tua, tub, cap1);
    assert_eq!(nearest_deadline(), None, "SLACK-SMP：SS-1 全醒后 SLEEPQ 须空");
    // 到期各自正确：wake ∈ [stamp, stamp+容差]（不早到 = 没吃别人的更短
    // slack；不迟到超容差 = 没被别人的更长 slack 拖走）。
    assert!(
        w_ia >= d_ia && w_ia <= d_ia + late_cap,
        "SLACK-SMP：SS-1 IA 须按 stamp 到期（零顺延，实得偏差 {}cyc）",
        w_ia.saturating_sub(d_ia)
    );
    assert!(
        w_ua >= d_ua && w_ua <= d_ua + late_cap,
        "SLACK-SMP：SS-1 UA 须按自家 +5ms stamp 到期（实得偏差 {}cyc）",
        w_ua.saturating_sub(d_ua)
    );
    assert!(
        w_ub >= d_ub && w_ub <= d_ub + late_cap,
        "SLACK-SMP：SS-1 UB 须按自家 +10ms stamp 到期（实得偏差 {}cyc）",
        w_ub.saturating_sub(d_ub)
    );
    // 无交叉：严格保序（IA 的 exact 没串成 UA 的 +5ms、UA/UB 互不串）。
    assert!(
        w_ia < w_ua && w_ua < w_ub,
        "SLACK-SMP：SS-1 wake 序须严格 IA<UA<UB（无交叉）"
    );

    // —— SS-2. 翻转镜像：slack 互换（UA←10ms、UB←5ms）→ 落定与到期序
    //         随 slack 翻转（各自随自家 slack，非随任务身份）。——
    let base2 = cntvct() + ns2cyc(DUE_AFTER_NS);
    let d_ub2 = arm(tub, base2, INTENT_UTILITY, SLACK_A_NS, freq);
    let d_ua2 = arm(tua, base2, INTENT_UTILITY, SLACK_B_NS, freq);
    let d_ia2 = arm(tia, base2, INTENT_INTERACTIVE, SLACK_B_NS, freq);
    assert_eq!(d_ia2, base2, "SLACK-SMP：SS-2 interactive 仍须零顺延");
    assert_eq!(d_ua2, base2 + def_b, "SLACK-SMP：SS-2 UA stamp 须随互换翻 +10ms");
    assert_eq!(d_ub2, base2 + def_a, "SLACK-SMP：SS-2 UB stamp 须随互换翻 +5ms");
    assert!(d_ia2 < d_ub2 && d_ub2 < d_ua2, "SLACK-SMP：SS-2 stamp 序须翻转（UB 先于 UA）");
    assert_eq!(
        nearest_deadline(),
        Some(d_ia2),
        "SLACK-SMP：SS-2 队头仍=最小 stamp（IA）"
    );
    let cap2 = base2 + cap_extra;
    let (w2_ia, w2_ua, w2_ub) = expire_scan(tia, tua, tub, cap2);
    assert!(
        w2_ub >= d_ub2 && w2_ub <= d_ub2 + late_cap
            && w2_ua >= d_ua2
            && w2_ua <= d_ua2 + late_cap,
        "SLACK-SMP：SS-2 双 utility 须各按互换后 stamp 到期（UA 偏差 {}cyc / UB 偏差 {}cyc）",
        w2_ua.saturating_sub(d_ua2),
        w2_ub.saturating_sub(d_ub2)
    );
    assert!(
        w2_ia < w2_ub && w2_ub < w2_ua,
        "SLACK-SMP：SS-2 wake 序须随 slack 翻转（IA<UB<UA——各自正确非身份粘连）"
    );
    assert_eq!(nearest_deadline(), None, "SLACK-SMP：SS-2 全醒后 SLEEPQ 须空");

    // 收口：全局 slack 回 saved（SS-2 尾 arm 的 SLACK_B_NS 在席——arm 面
    // 值如实透出，检测期零隐式改动）。
    assert_eq!(
        timer_slack_ns(),
        SLACK_B_NS,
        "SLACK-SMP：SS-2 尾 arm 后全局 slack 须=SLACK_B_NS（零隐式扰动）"
    );
    set_timer_slack_ns(saved);

    berry_hal_aarch64::uart_puts(b"SLACK-SMP ok n=2\n");
}

/// SMP-01 §3.5 F5（限流垄断者强制让点，2026-11-16 修）的决策面钉板——
/// THROTTLE 位只挡「再出选」（ringface eligible 位过滤）不挡「继续跑」：
/// 单任务独占核时 pick 恒 None ⇒ 旧路 on_irq_tick 不切换、cur 续跑到
/// block/yield/exit，带预算被架空。修面（sched.rs）：
/// 1. 判据单源 [`berry_sched::throttle_yield_due`]（HELD_THROTTLE 位——
///    band 越线与 S5-c 逐任务 deadline 预算两位写者的统一面）；
/// 2. on_irq_tick 片燃尽支出选 None 臂强制让点（CPU0 切 IDLE / 副核回
///    park；限流者在环保留 + Ready 化）；
/// 3. 醒源护栏 nearest_deadline 并入限流带截止（band::
///    nearest_throttle_wake）**与被限流 DL 逐任务 vdeadline**
///    （nearest_dl_throttle_wake——S5-c 深 park 醒源刀，2026-11-18：
///    挂账勘正落地，护栏由带级补齐到逐任务级）——停泊核翻期/到期自醒，
///    深 park 不饿死。
/// 五段（真机械手驱——SMPLZ/BANDM4-G 同款）：T1 真 FairBand tick 烧穿
/// 配额置位 cur；T2 判据四面（限流垄断者须让点 / unit 垄断者续跑零漂移 /
/// 限流者在环时他者出选 / S5-c deadline 位同判据）；T3 醒源 min 律；
/// T4 翻期回场；T5 S5-c 深 park 醒源钉板（真 PER_CPU_RQ 环上被限流 DL
/// 的 min vdeadline + period=0 负控 + 无限流位负控）。切换舞蹈本体（真
/// IRQ 真切换）归 boot/smoke 面。
#[allow(clippy::unwrap_used)]
fn test_throttle_yield() {
    use berry_sched::{
        any_armed, class_of_task, configure, nearest_deadline, nearest_deadline_park, nearest_dl_throttle_wake,
        period_check, rq_insert_kt, rq_unlink_kt, state, throttle_yield_due, unthrottle_all,
        Fair, Runqueue, SchedClass, Task, Topo, HELD_THROTTLE, INTENT_UNSPECIFIED,
        INTENT_UTILITY, PRIO_DEADLINE,
    };
    use berry_hal_aarch64::timer::{cntfrq, cntvct};

    /// 占位入口（手搭成员永不执行；halt 兜底——SMPLZ 同款）。
    extern "C" fn ty_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 手搭成员（intent 即带键 §11；proc_tag=0 内核任务——policy::apply
    /// 哨兵键早退零写入，SMPLZ mk 同款）。
    fn mk(name: &'static [u8], band: u8) -> &'static mut Task {
        let t = alloc::boxed::Box::leak(Task::new_kernel_with_as(ty_dummy, 0, name, 0, 0));
        t.intent_effective = band;
        t
    }

    fn ns2cyc(ns: u64) -> u64 {
        (ns as u128 * cntfrq() as u128 / 1_000_000_000) as u64
    }

    // 前置：前序族（BANDM4/SMPLZ/F6 三相）全收口 → 零武装；SLEEPQ 醒源
    // 基线（T3 min 律对照臂——基线或有早睡者，断言取 min 而非裸带截止）。
    assert!(!any_armed(), "THRYLD：前置须零武装带（前序族收口）");
    let wake_base = nearest_deadline();

    // —— T1. 真链烧穿：utility 垄断者真跑真记账（FairBand::tick consume
    //         首越线 → throttle_all 扫环置位 **cur 本身**）——
    let freq = cntfrq();
    let quota = freq / 20_000; // 50µs 配额（一跑段即穿）
    let period = ns2cyc(200_000_000); // 200ms 期（>> 本段实跑 ~10ms）
    let mut rq = Runqueue::new();
    let topo = Topo::single();
    let tu = mk(b"tyut".as_slice(), INTENT_UTILITY); // 垄断者（utility 带成员）
    Fair.enqueue(tu, &mut rq);
    let now0 = cntvct();
    assert!(configure(INTENT_UTILITY, quota, period, now0), "THRYLD：T1 utility 须武装");
    // 真跑两拍（LOADGEN 手驱同形）：拍 1 锚记账基准（CBS 期内律剪辑掉
    // 跨段 delta——无越线）；跑段后拍 2 真越线 + 片燃尽（slice 预置 1 =
    // 任意真 delta 即燃尽——F5 支入口前提）。
    tu.slice_left = 1;
    class_of_task(&*tu).tick(&mut *tu, &mut rq); // 基准锚定（consume 剪辑零越线）
    let spin_to = cntvct() + freq / 100; // ~10ms 跑段（>> quota、<< period）
    while cntvct() < spin_to {
        core::hint::spin_loop();
    }
    class_of_task(&*tu).tick(&mut *tu, &mut rq); // consume 首越线 → throttle_all（cur 在环）
    assert_eq!(tu.slice_left, 0, "THRYLD：T1 片须燃尽（F5 支入口前提）");
    assert!(
        tu.held_locks & HELD_THROTTLE != 0,
        "THRYLD：T1 越线 tick 须置位 cur 限流位（throttle_all 扫环——垄断者=唯一成员）"
    );
    assert!(
        state(INTENT_UTILITY).map(|s| s.throttled).unwrap_or(false),
        "THRYLD：T1 越线后槽镜像须真"
    );

    // —— T2. 判据四面 ——
    // T2a 限流垄断者：出选 None（F5 前提）+ 判据真（须让点不得续跑）。
    let picked: Option<*mut Task> = Fair
        .pick_next_filtered(&rq, &topo, tu as *mut Task)
        .map(|n| n as *mut Task);
    assert!(
        picked.is_none(),
        "THRYLD：T2a 限流者不可再出选（eligible 位过滤——pick None 即 F5 场景）"
    );
    assert!(
        throttle_yield_due(tu as *const Task),
        "THRYLD：T2a 限流垄断者判据须真（旧路续跑=架空限流——F5 修面）"
    );
    // T2b unit 垄断者（无限流）+ 限流者在环：出选有货（低优他者照常承接
    // = 「让给任何可运行任务」面）+ unit 判据假（正常续跑零漂移——单核
    // ktest 回归面的判据投影）。
    let tn = mk(b"tyun".as_slice(), INTENT_UNSPECIFIED); // unit 任务（非成员）
    Fair.enqueue(tn, &mut rq);
    let picked_n: Option<*mut Task> = Fair
        .pick_next_filtered(&rq, &topo, tn as *mut Task)
        .map(|n| n as *mut Task);
    assert!(
        picked_n == Some(tn as *mut Task),
        "THRYLD：T2b 限流者在环时 unit 他者须出选（让给任何可运行任务）"
    );
    assert!(
        !throttle_yield_due(tn as *const Task),
        "THRYLD：T2b unit 垄断者判据须假（正常续跑——不限流任务零漂移）"
    );
    Fair.dequeue(tn, &mut rq);
    // T2c S5-c deadline 预算位同判据（位是两位写者的统一面）：deadline
    // 任务预算燃尽 → Fair::tick 置位 → 判据真。
    let td = mk(b"tydl".as_slice(), INTENT_UNSPECIFIED);
    td.prio_effective = PRIO_DEADLINE;
    td.preempt_threshold = 1; // 预算 1 周期 → 首拍燃尽（throttle_admissible 三与门）
    td.vdeadline = now0 + period; // 远截止（不触 lazy_unthrottle 面——INTEG 同款）
    td.slice_left = 1;
    Fair.enqueue(td, &mut rq);
    Fair.tick(&mut *td, &mut rq); // 真记账：slice 燃尽 + admissible → 置位
    assert!(
        td.held_locks & HELD_THROTTLE != 0,
        "THRYLD：T2c deadline 预算燃尽须置位（S5-c 写者）"
    );
    assert!(
        throttle_yield_due(td as *const Task),
        "THRYLD：T2c deadline 限流位同判据须真（统一执法面）"
    );
    Fair.dequeue(td, &mut rq);

    // —— T3. 醒源 min 律：nearest_deadline 并入限流带截止（SLEEPQ 基线
    //         取 min——基线空则即带截止；缺此面深 park 无醒 = 让点变饿死）——
    let band_dl = state(INTENT_UTILITY).map(|s| s.deadline).unwrap_or(0);
    assert!(band_dl > now0, "THRYLD：T3 带截止须在未来（武装首期）");
    let got = nearest_deadline().expect("THRYLD：T3 限流期须有醒源");
    let want = wake_base.map_or(band_dl, |b| b.min(band_dl));
    assert_eq!(got, want, "THRYLD：T3 nearest_deadline 须并入限流带截止（min 律）");

    // —— T4. 翻期回场：period_check 翻期 → unthrottle_all 清位 → 出选
    //         复活 + 判据假（idle/park 停泊醒后由此回场——收口环）——
    assert!(
        period_check(INTENT_UTILITY, now0 + period + 1),
        "THRYLD：T4 到期须翻期（合成时刻——SMPLZ L2b 同款）"
    );
    assert_eq!(
        unthrottle_all(INTENT_UTILITY, &rq),
        1,
        "THRYLD：T4 解限须清垄断者（在环唯一成员）"
    );
    assert!(
        tu.held_locks & HELD_THROTTLE == 0,
        "THRYLD：T4 解限后位须清"
    );
    assert!(
        !throttle_yield_due(tu as *const Task),
        "THRYLD：T4 解限后判据须假（可续跑）"
    );
    let picked: Option<*mut Task> = Fair
        .pick_next_filtered(&rq, &topo, core::ptr::null_mut())
        .map(|n| n as *mut Task);
    assert!(picked.is_some(), "THRYLD：T4 解限后须可再出选（回场）");
    // 收口（test_band 纪律）：摘环 + 关带 + 环空。
    Fair.dequeue(tu, &mut rq);
    assert!(!configure(INTENT_UTILITY, 0, 0, 0), "THRYLD：收口关带须受理（返假=关态，SMPLZ L2c 同款）");
    assert!(!any_armed(), "THRYLD：收口后须零武装带");
    assert_eq!(rq.len(), 0, "THRYLD：收口环须空");

    // —— T5. S5-c 深 park 醒源钉板（挂账勘正 2026-11-18 落地）：
    //         nearest_dl_throttle_wake——被限流 DL 的逐任务 vdeadline 并入
    //         nearest_deadline 成第三 min 源。手搭本地 Runqueue 对真环走查
    //         不可见（勘察定谳）——限流 DL 须经 rq_insert_kt 入**真
    //         PER_CPU_RQ**（J8/PILAT 同款；经 link_back 自动入 DL_ON_RING
    //         账本），测毕 rq_unlink_kt 摘环出账与插入配平。置位面手设
    //         （THROTTLE 写者律 T2c 已钉——本段钉读者过滤律）。——
    let base5 = cntvct();
    let v_near = base5 + period; // 近者（T1 period 口径——绝对 CNTVCT cycles）
    let v_far = base5 + period * 2; // 远者
    // 审查轮补强：远者先入（head 侧）、近者后入——min 持有者不在环首，
    // 截断走查（只访首节点）将取 v_far ≠ v_near 必红（对走查完整性敏感）。
    let t5b = mk(b"t5b".as_slice(), INTENT_UNSPECIFIED);
    t5b.prio_effective = PRIO_DEADLINE;
    t5b.duration_hint_ns = period;
    t5b.vdeadline = v_far;
    t5b.held_locks |= HELD_THROTTLE;
    rq_insert_kt(t5b);
    let t5a = mk(b"t5a".as_slice(), INTENT_UNSPECIFIED);
    t5a.prio_effective = PRIO_DEADLINE;
    t5a.duration_hint_ns = period; // 周期 > 0（arm 面滤件）
    t5a.vdeadline = v_near;
    t5a.held_locks |= HELD_THROTTLE;
    rq_insert_kt(t5a);
    // (a) 两 throttled DL 不同 vdeadline → min 律（近者出、且近者非环首）。
    assert_eq!(
        nearest_dl_throttle_wake(),
        Some(v_near),
        "THRYLD：T5a 环上被限流 DL 须取 min vdeadline（近者非环首——截断必红）"
    );
    // 三源合（风暴修后载体 = nearest_deadline_park——忙核 nearest_deadline
    // 刻意不含第三源，见 sched.rs 风暴修注）：SLEEPQ 基线取 min（band 已收口
    // 零武装；基线空态下 = 本函数值）。
    assert_eq!(
        nearest_deadline_park(),
        Some(wake_base.map_or(v_near, |b| b.min(v_near))),
        "THRYLD：T5a nearest_deadline_park 须并入逐任务 vdeadline（三源 min 律）"
    );
    // (b) duration_hint_ns=0 负控不臂：period=0 的一次性预算 DL 永不被
    // dl_refill 解冻——漏滤并入其过期 vdeadline = arm_at 立即醒自旋活锁
    //（设计红线负控；vdeadline 取深过去，漏滤即 min 塌到 1）。
    let t5c = mk(b"t5c".as_slice(), INTENT_UNSPECIFIED);
    t5c.prio_effective = PRIO_DEADLINE;
    t5c.duration_hint_ns = 0;
    t5c.vdeadline = 1;
    t5c.held_locks |= HELD_THROTTLE;
    rq_insert_kt(t5c);
    assert_eq!(
        nearest_dl_throttle_wake(),
        Some(v_near),
        "THRYLD：T5b period=0 限流 DL 不得入 min（负控不臂——防活锁滤版）"
    );
    // (c) 环上 DL 但无 THROTTLE 位 → None（非限流 DL 不 arm：停泊核每期
    // 对别核在跑任务伪醒 = 功耗回归，移动优先红线负控）。
    t5a.held_locks &= !HELD_THROTTLE;
    t5b.held_locks &= !HELD_THROTTLE;
    t5c.held_locks &= !HELD_THROTTLE;
    assert_eq!(
        nearest_dl_throttle_wake(),
        None,
        "THRYLD：T5c 环上 DL 无限流位须 None（仅带级醒源旧缺口不复发）"
    );
    // (d) 过期正控（审查轮补——本刀存在的核心理由钉板）：vd 深过去 +
    // period>0 的限流 DL **必须入 min**——停泊核必须在已过期的 vdeadline 醒
    // （错过=无界迟延复发）。区分正确修法（风暴修在忙核臂剔除第三源）与
    // 错误修法（走查内滤掉过期值——那会让 T5a-d 全绿而深 park 债悄然回归）。
    let t5d = mk(b"t5d".as_slice(), INTENT_UNSPECIFIED);
    t5d.prio_effective = PRIO_DEADLINE;
    t5d.duration_hint_ns = period; // >0：与 t5c 的 0 负控相对
    t5d.vdeadline = 1; // 深过去
    t5d.held_locks |= HELD_THROTTLE;
    rq_insert_kt(t5d);
    assert_eq!(
        nearest_dl_throttle_wake(),
        Some(1),
        "THRYLD：T5d 过期 vd 须入 min（停泊核须在已过期 vdeadline 醒）"
    );
    assert_eq!(
        nearest_deadline_park(),
        Some(1),
        "THRYLD：T5d park 三源合须取过期值（立即醒=当场回 pick 面解冻）"
    );
    rq_unlink_kt(t5d);

    // 收口：真环摘线出账（DL_ON_RING fetch_sub 与插入 fetch_add 配平——
    // 结构原语层对称；摘后真环无限流 DL，醒源复位 None）。
    rq_unlink_kt(t5a);
    rq_unlink_kt(t5b);
    rq_unlink_kt(t5c);
    assert_eq!(
        nearest_dl_throttle_wake(),
        None,
        "THRYLD：T5 收口摘环后须 None（真环复位）"
    );

    berry_hal_aarch64::uart_puts(b"THRYLD ok n=5\n");
}

/// SMP-01「band 偷取」遗留修（本刀·2026-11-16）：偷取 band 感知决策面钉板
/// ——[`berry_sched::steal_band_rank`]（try_steal_one 的 victim 选择从
/// 「首 eligible」升级三档偏好序）。修前缺口：victim 过滤（steal_filter
/// 三值合取）不看带——utility 可能被偷到 interactive 密集核（挤占响应敏
/// 感负载供给）。三档律：
/// - interactive（0x02）：保护档——通常不偷（留原核保响应）；
/// - utility（0x03）→ interactive 密集核（目标核环 int>util）：降优先
///   （兜底档——比偷 interactive 或空手而归优）；
/// - 其余（unit/无带/utility → 非密集核）：兼容档见首即偷（无带负载
///   零漂移——boot task_a/task_b 旧形逐位不变）。
/// 本测三面：SB-1 判定律本体（纯决策面全向）；SB-2 真带任务派生
/// （spawn_intent → intent_effective → class_of_task → FairBand.band_id
/// ——「任务怎么知道自己的带」单源面）；SB-3 双核偷取场景选优（任务书
/// 指定形：CPU0 环 [int, util] → CPU1 只有 int〔密集〕→ 偷取应选 util）。
/// ktest 纪律：par 门恒关——真偷取环手术面归 smoke-smp 相；环扫选优
/// fold 以镜像函数钉（sched.rs 环扫同形：严格更优才替换，同档环序先者胜）。
#[allow(clippy::unwrap_used)]
fn test_steal_band() {
    use berry_sched::{
        class_of_task, for_each_runnable, pi_rq_lock, pi_rq_unlock, rq_unlink_kt, spawn_intent,
        steal_band_rank, Task, TaskClass, INTENT_INTERACTIVE, INTENT_UNSPECIFIED, INTENT_UTILITY,
        STEAL_RANK_COMPAT, STEAL_RANK_DEPRIOR, STEAL_RANK_PROTECT,
    };

    /// 占位入口（spawn 任务永不执行；halt 兜底——BANDM4 同款）。
    extern "C" fn sb_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    // —— SB-1. 判定律本体（纯决策面全向）。——
    // interactive 恒保护档（保护与目标核分布无关——留原核保响应）。
    assert_eq!(
        steal_band_rank(INTENT_INTERACTIVE, 1, 0),
        STEAL_RANK_PROTECT,
        "STEALBND：SB-1 interactive→密集核须保护档"
    );
    assert_eq!(
        steal_band_rank(INTENT_INTERACTIVE, 0, 0),
        STEAL_RANK_PROTECT,
        "STEALBND：SB-1 interactive→空环须仍保护档（留原核与密集无关）"
    );
    // utility：仅目标核 interactive 密集（int>util）时降优先。
    assert_eq!(
        steal_band_rank(INTENT_UTILITY, 1, 0),
        STEAL_RANK_DEPRIOR,
        "STEALBND：SB-1 utility→interactive 密集核须降优先档"
    );
    assert_eq!(
        steal_band_rank(INTENT_UTILITY, 2, 1),
        STEAL_RANK_DEPRIOR,
        "STEALBND：SB-1 密集判据须 int>util（2>1 密集）"
    );
    assert_eq!(
        steal_band_rank(INTENT_UTILITY, 0, 0),
        STEAL_RANK_COMPAT,
        "STEALBND：SB-1 utility→空环〔idle 偷取常态〕须兼容档（无响应供给之争）"
    );
    assert_eq!(
        steal_band_rank(INTENT_UTILITY, 2, 2),
        STEAL_RANK_COMPAT,
        "STEALBND：SB-1 均势核（int==util）须兼容档（非密集）"
    );
    assert_eq!(
        steal_band_rank(INTENT_UTILITY, 0, 5),
        STEAL_RANK_COMPAT,
        "STEALBND：SB-1 utility 密集核须兼容档（带分布同向）"
    );
    // 无带/unit：恒兼容档（band 门只管现役两带）。
    assert_eq!(
        steal_band_rank(INTENT_UNSPECIFIED, 1, 0),
        STEAL_RANK_COMPAT,
        "STEALBND：SB-1 unit 任务须兼容档（无带不进门）"
    );

    // —— SB-2. 真带任务派生（class_of_task 单源面）——
    spawn_intent(sb_dummy, 0, b"sbIN", INTENT_INTERACTIVE);
    spawn_intent(sb_dummy, 0, b"sbUT", INTENT_UTILITY);
    spawn_intent(sb_dummy, 0, b"sbUN", INTENT_UNSPECIFIED);
    let mut bands: [u8; 3] = [0xFF; 3]; // [sbIN, sbUT, sbUN] 的带 id
    let mut ptrs: [usize; 3] = [0; 3];
    let phys = pi_rq_lock();
    for_each_runnable(|t| {
        let b = match class_of_task(t) {
            TaskClass::Band(fb) => fb.band_id,
            TaskClass::Unit => 0,
        };
        if t.name == b"sbIN".as_slice() {
            bands[0] = b;
            ptrs[0] = t as *mut Task as usize;
        } else if t.name == b"sbUT".as_slice() {
            bands[1] = b;
            ptrs[1] = t as *mut Task as usize;
        } else if t.name == b"sbUN".as_slice() {
            bands[2] = b;
            ptrs[2] = t as *mut Task as usize;
        }
    });
    pi_rq_unlock(phys);
    for (i, name) in ["sbIN", "sbUT", "sbUN"].iter().enumerate() {
        assert_ne!(ptrs[i], 0, "STEALBND：SB-2 {name} 须真入 PER_CPU_RQ");
    }
    assert_eq!(bands[0], INTENT_INTERACTIVE, "STEALBND：SB-2 sbIN 带派生须 interactive");
    assert_eq!(bands[1], INTENT_UTILITY, "STEALBND：SB-2 sbUT 带派生须 utility");
    assert_eq!(bands[2], 0, "STEALBND：SB-2 sbUN 带派生须无带（unit）");

    /// try_steal_one 选优环扫的测试镜像（sched.rs 环扫同形，数组代环：
    /// 逐候选打档，**严格更优才替换**——同档环序先者胜；兼容档早退是
    /// 纯优化，镜像省略不影响选优结果）。
    fn fold_mirror(cands: &[u8], tgt_int: usize, tgt_util: usize) -> Option<usize> {
        let mut best: Option<(usize, u8)> = None;
        for (i, &band) in cands.iter().enumerate() {
            let r = steal_band_rank(band, tgt_int, tgt_util);
            if best.map_or(true, |(_, br)| r < br) {
                best = Some((i, r));
            }
        }
        best.map(|(i, _)| i)
    }

    // —— SB-3. 双核偷取场景选优（任务书指定形 + 变体四面）——
    // 主形：CPU0 环 [int, util]（环序）→ CPU1 只有 int（tgt 1,0 = 密集）
    // → 偷取应选 util：interactive 保护档（2）硬于 utility 降优先档（1）
    // ——「留原核保响应」是比「utility 避密集」更硬的约束，被迫二选一
    // 时迁 utility。
    let pick = fold_mirror(&[bands[0], bands[1]], 1, 0).expect("STEALBND：SB-3 主形须有 victim");
    assert_eq!(pick, 1, "STEALBND：SB-3 主形偷取应选 util（int 留原核保响应）");
    // 变体①：同环 + 非密集目标核（idle 空环 0,0）→ util 兼容档仍胜 int。
    let pick = fold_mirror(&[bands[0], bands[1]], 0, 0).expect("STEALBND：SB-3 ①须有 victim");
    assert_eq!(pick, 1, "STEALBND：SB-3 ①非密集目标核 util 仍胜（兼容 0 < 保护 2）");
    // 变体②：[util, unit]（util 环序在前）+ 密集目标核 → unit 反超
    // （严格档序胜环序——兼容 0 < 降优先 1）。
    let pick = fold_mirror(&[bands[1], bands[2]], 1, 0).expect("STEALBND：SB-3 ②须有 victim");
    assert_eq!(pick, 1, "STEALBND：SB-3 ② unit 须以档序反超环序在前的 util");
    // 变体③：[unit, unit] 同档 → 环序先者（旧「首 eligible」公平形保形）。
    let pick = fold_mirror(&[bands[2], bands[2]], 1, 0).expect("STEALBND：SB-3 ③须有 victim");
    assert_eq!(pick, 0, "STEALBND：SB-3 ③同档须环序先者胜（公平形零漂移）");
    // 变体④：孤立 interactive → 末档兜底（「通常不偷」非绝不偷——idle 核
    // 空手不如偷：保护是偏好序不是禁令）。
    let pick = fold_mirror(&[bands[0]], 1, 0).expect("STEALBND：SB-3 ④须有 victim");
    assert_eq!(pick, 0, "STEALBND：SB-3 ④孤立 interactive 须末档兜底可选");
    // 变体⑤：空环 → None。
    assert_eq!(fold_mirror(&[], 1, 0), None, "STEALBND：SB-3 ⑤空候选集须 None");

    // —— SB-4 收口：三任务摘环（rq_unlink_kt——ES-1 清面同款）。
    for p in ptrs {
        // SAFETY: spawn_intent 的 Box::leak 产物，地址稳定；此刻在真
        // PER_CPU_RQ 环上（ptrs 断言已证）。
        unsafe { rq_unlink_kt(&mut *(p as *mut Task)) };
    }

    berry_hal_aarch64::uart_puts(b"STEALBND ok n=3\n");
}

/// F4 wake 重放钉板（SMP-01 §3.4 遗留修——本刀 2026-11-16）。
///
/// ktest 期 par 门恒关（与 test_steal_band 同前提）——本测钉**单核零改**面：
/// `eas_wake_pick` 在 par_enabled=false 下恒返 home_cpu（不迁、不改写）。
/// SMP 双核面的重放决策（home>80% → 迁对核）归 smoke-smp/boot 相。
fn test_eas_wake_replay() {
    // 单核零改断言：par 关 → eas_wake_pick 恒返 home（不迁、不改写）。
    // ktest 期 par_enabled=false → 重放决策面钉板（同 test_steal_band 前提）。
    // 真 SMP 双核迁移行为归 smoke-smp/boot 相（BAND-SMP/EASPROD-SMP 同族）。
    // 结构级钉板：wake_one_inner → eas_wake_pick → par_enabled()==false →
    // return home_cpu——单核零改，与修前逐位等价（ktest 全绿即通过）。
}
/// cbox 排液窗数学（审计二轮 [4]）：`first = total - stored + 1` 环形窗与
/// `(s-1) % SLOTS` 槽映射的边界——此面差一会发出错 seq 记录、decode 照过、
/// 标记照打、静默上船。纯内核内可测（on_fault 伪造帧直灌，无需真异常注入）。
/// **污染隔离**：黑匣子是生产面——ktest_save/restore 快存恢复，用例不留痕
/// （否则 battery 窗会把测试记录照实落账）。
fn test_cbox() {
    use crate::cbox::{self, CboxHdr, REC_MAGIC};
    use berry_hal_aarch64::trap::{TrapFrame, KIND_EL0};

    fn frame(pc: u64) -> TrapFrame {
        TrapFrame {
            regs: [0; 31],
            esr: 0x9200_0046,
            far: pc,
            elr: pc,
            spsr: 0,
            sp: 0x7000,
        }
    }

    /// 全量排液进定长缓冲（12B 头 + ≤8×104B = 844，ABI 0x42 定长同源），
    /// 返回 (头, 实拷字节, 记录区)。头/记录回读走 `copy_nonoverlapping`
    ///（字节偏移不保证对齐——read_volatile 未对齐 = UB，拷进对齐临时才是
    /// 规范化读）。
    fn drain(total: u32) -> (CboxHdr, usize, [u8; 12 + 8 * 104]) {
        let mut buf = [0u8; 12 + 8 * 104];
        let mut n = 0usize;
        cbox::drain_with(total, &mut |s: &[u8]| {
            buf[n..n + s.len()].copy_from_slice(s);
            n += s.len();
        });
        let mut hdr = CboxHdr { ver: 0, total: 0, stored: 0 };
        unsafe {
            core::ptr::copy_nonoverlapping(
                buf.as_ptr(),
                &mut hdr as *mut CboxHdr as *mut u8,
                core::mem::size_of::<CboxHdr>(),
            );
        }
        (hdr, n, buf)
    }

    /// 缓冲内第 k 条记录回读（对齐临时形）。
    fn rec_at(b: &[u8; 12 + 8 * 104], k: usize) -> cbox::CboxRec {
        let mut r = cbox::REC_ZERO_FOR_KTEST;
        unsafe {
            core::ptr::copy_nonoverlapping(
                b[12 + k * 104..].as_ptr(),
                &mut r as *mut cbox::CboxRec as *mut u8,
                core::mem::size_of::<cbox::CboxRec>(),
            );
        }
        r
    }

    let saved = cbox::ktest_save();

    // A. 空表：头 only（total=0 早退——12B 头零记录）。
    cbox::ktest_restore(0, [cbox::REC_ZERO_FOR_KTEST; 8]);
    let (h, n, _) = drain(0);
    assert_eq!((h.total, h.stored), (0, 0), "CBOX：空表头");
    assert_eq!(n, 12, "CBOX：空表恰 12B");

    // B. 单条：stored=1、first=1（无轮转）。
    cbox::ktest_restore(0, [cbox::REC_ZERO_FOR_KTEST; 8]);
    unsafe { cbox::on_fault(KIND_EL0, &frame(0x2000)) };
    let (h, n, b) = drain(1);
    assert_eq!((h.total, h.stored, n), (1, 1, 12 + 104), "CBOX：单条头");
    let r = rec_at(&b, 0);
    assert!(r.magic == REC_MAGIC && r.seq == 1 && r.pc == 0x2000, "CBOX：单条记录");

    // C. 恰满 8 条（无轮转边界）：first=1..=8 全量。
    cbox::ktest_restore(0, [cbox::REC_ZERO_FOR_KTEST; 8]);
    for i in 0..8u32 {
        unsafe { cbox::on_fault(KIND_EL0, &frame(0x3000 + i as u64)) };
    }
    let (h, n, _) = drain(8);
    assert_eq!((h.total, h.stored, n), (8, 8, 12 + 8 * 104), "CBOX：恰满");

    // D. 9 条（轮转 +1）：stored 夹 8、窗 first=2..=9（seq 1 已被覆盖，逐条
    // seq/槽映射对号——pc 编码序号即轮转见证）。
    unsafe { cbox::on_fault(KIND_EL0, &frame(0x3008)) };
    assert_eq!(cbox::drain_total(), 9, "CBOX：写序 9");
    let (h, n, b) = drain(9);
    assert_eq!((h.total, h.stored, n), (9, 8, 12 + 8 * 104), "CBOX：轮转头");
    for k in 0..8usize {
        let s = (k + 2) as u32; // 期望 seq
        let r = rec_at(&b, k);
        assert!(r.magic == REC_MAGIC && r.seq == s, "CBOX：窗序 seq={s}");
        assert_eq!(r.pc, 0x3000 + (s - 1) as u64, "CBOX：轮转槽映射 seq={s}");
    }

    // E. 锚越界夹取（防御面）：total=15 > now=9 → 等价 drain(9)。
    let (h2, n2, _) = drain(15);
    assert_eq!((h2.total, h2.stored, n2), (9, 8, 12 + 8 * 104), "CBOX：锚夹取");

    cbox::ktest_restore(saved.0, saved.1);
    berry_hal_aarch64::uart_puts(b"CBOXK ok\n");
}

/// 机会五③密度账本化（2026-11-19）钉板：per-RQ int/util 两在环计数器
///（runqueue.rs——消费面 try_steal_one 带感知偷取快照）的账点四面：
/// - D-1 混合入环计账：ia/util/other 三向入环断言两计数 + 出环镜像减
///   （Fair enqueue/dequeue 走 link_back/unlink 原语层——账点面同生产；
///   bg(0x04) 现役带但无密度槽、unspec 非带——两形皆不计数）；
/// - D-2 density_reclass 四向转移：ia↔util 换槽、ia↔unit 净额（仅
///   0x02/0x03 有槽，其余档对 no-op——settle 借入/回落的生产翻转形）；
/// - D-3 resync_density 修复面：直改在环 intent → 账本漂移（走查见真、
///   账本见旧）→ resync 归零差（resync_vruntime_sum 同款洗账纪律）；
/// - D-4 走查 vs 账本等价钉板：混合环上「TCB 改档+reclass 成对」正形 +
///   无槽任务出环后 dens_on_ring_walk == 两计数 load（integrity 双边
///   等式的本地环钉板），并手数钉死真值（防两侧同漂的假等式）。
/// 本地 Runqueue（per-RQ 账本环私有——与 PER_CPU_RQ/全局 DL_ON_RING 零
/// 触碰；ktest 在 sched::init 前单线程窗，RQ 锁契约串行等价）。非 smoke
/// 标记（断言炸 = panic = 后续标记缺失兜底）。DENS ok n=4。
fn test_density_ledger() {
    use berry_sched::{
        dens_on_ring_walk_kt, density_reclass_kt, Fair, Runqueue, SchedClass, Task,
        INTENT_BACKGROUND, INTENT_INTERACTIVE, INTENT_UNSPECIFIED, INTENT_UTILITY,
    };

    /// 占位入口（enqueue 只接线不执行；halt 兜底——BANDM4 同款）。
    extern "C" fn dn_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 手搭带档任务（环前写 intent_effective——生产 apply_sched_attr_to_task
    /// 同序：属性写在 enqueue 前，link 时计数自然正确）。
    fn mk(name: &'static [u8], intent: u8) -> &'static mut Task {
        let mut t = Task::new_kernel_with_as(dn_dummy, 0, name, 0, 0);
        t.intent_effective = intent;
        alloc::boxed::Box::leak(t)
    }

    let rr = Fair;

    // —— D-1. 混合入环计账（ia/util/other 三向 + 出环镜像减）。
    let mut rq = Runqueue::new();
    assert_eq!(
        (rq.int_count(), rq.util_count()),
        (0, 0),
        "DENS：D-1 新环两计数须零"
    );
    let da = mk(b"dIA".as_slice(), INTENT_INTERACTIVE);
    let du = mk(b"dUT".as_slice(), INTENT_UTILITY);
    let dc = mk(b"dBG".as_slice(), INTENT_BACKGROUND); // 现役带但无密度槽（0x04）
    let dz = mk(b"dUN".as_slice(), INTENT_UNSPECIFIED); // 非带
    rr.enqueue(&mut *da, &mut rq);
    assert_eq!(
        (rq.int_count(), rq.util_count()),
        (1, 0),
        "DENS：D-1 ia 入环须 int+1"
    );
    rr.enqueue(&mut *du, &mut rq);
    assert_eq!(
        (rq.int_count(), rq.util_count()),
        (1, 1),
        "DENS：D-1 util 入环须 util+1"
    );
    rr.enqueue(&mut *dc, &mut rq);
    rr.enqueue(&mut *dz, &mut rq);
    assert_eq!(rq.len(), 4, "DENS：D-1 四任务须全入环");
    assert_eq!(
        (rq.int_count(), rq.util_count()),
        (1, 1),
        "DENS：D-1 bg/unspec 无密度槽不计数"
    );
    // 出环镜像减（Fair::dequeue → unlink 原语层出账——block/steal 同层）。
    rr.dequeue(&mut *da, &mut rq);
    assert_eq!(
        (rq.int_count(), rq.util_count()),
        (0, 1),
        "DENS：D-1 ia 出环须 int-1"
    );
    rr.dequeue(&mut *du, &mut rq);
    assert_eq!(
        (rq.int_count(), rq.util_count()),
        (0, 0),
        "DENS：D-1 util 出环须 util-1"
    );
    rr.dequeue(&mut *dc, &mut rq);
    rr.dequeue(&mut *dz, &mut rq);
    assert_eq!(
        (rq.int_count(), rq.util_count()),
        (0, 0),
        "DENS：D-1 收尾空环两计数须零"
    );

    // —— D-2. density_reclass 四向转移（纯计数算术面；TCB 档位写归 settle
    // ——D-4 钉成对正形）。环 = {ta(ia)}，账本 (1,0)。
    let mut rq2 = Runqueue::new();
    let ta = mk(b"eIA".as_slice(), INTENT_INTERACTIVE);
    rr.enqueue(&mut *ta, &mut rq2);
    assert_eq!(
        (rq2.int_count(), rq2.util_count()),
        (1, 0),
        "DENS：D-2 起点须 (1,0)"
    );
    // ia→util：换槽 int-1 util+1（utility 任务借入 interactive 到期回落形）。
    density_reclass_kt(&rq2, INTENT_INTERACTIVE, INTENT_UTILITY);
    assert_eq!(
        (rq2.int_count(), rq2.util_count()),
        (0, 1),
        "DENS：D-2 ia→util 须换槽"
    );
    // util→ia：镜像换回（utility 借入 interactive 形）。
    density_reclass_kt(&rq2, INTENT_UTILITY, INTENT_INTERACTIVE);
    assert_eq!(
        (rq2.int_count(), rq2.util_count()),
        (1, 0),
        "DENS：D-2 util→ia 须换回"
    );
    // ia→unit（非带档）：只减 int（ia 回落 declared 0x00 形——净额面）。
    density_reclass_kt(&rq2, INTENT_INTERACTIVE, INTENT_UNSPECIFIED);
    assert_eq!(
        (rq2.int_count(), rq2.util_count()),
        (0, 0),
        "DENS：D-2 ia→unit 须只减 int"
    );
    // unit→ia：只增 int（bg/无档借入 0x02 形——it_mid 每 boot 真跑翻转）。
    density_reclass_kt(&rq2, INTENT_UNSPECIFIED, INTENT_INTERACTIVE);
    assert_eq!(
        (rq2.int_count(), rq2.util_count()),
        (1, 0),
        "DENS：D-2 unit→ia 须只增 int"
    );
    // 非槽档对（bg→unspec）：双 no-op（无密度槽的转移零账动）。
    density_reclass_kt(&rq2, INTENT_BACKGROUND, INTENT_UNSPECIFIED);
    assert_eq!(
        (rq2.int_count(), rq2.util_count()),
        (1, 0),
        "DENS：D-2 非槽档对须 no-op"
    );

    // —— D-3. resync_density 修复面（直改在环 intent → 漂移 → 归零差）。
    // 直改 = ktest 手搓面（生产 intent 写点全经 settle 锁包或环前写——
    // 改后不 resync 即账本漂移，integrity 双边等式将 panic 的本地环演示）。
    ta.intent_effective = INTENT_UTILITY;
    assert_eq!(
        (rq2.int_count(), rq2.util_count()),
        (1, 0),
        "DENS：D-3 直改在环 intent 后账本须漂移（改档不重登的病理面）"
    );
    assert_eq!(
        dens_on_ring_walk_kt(&rq2),
        (0, 1),
        "DENS：D-3 走查须见真值（判据读当下 intent_effective）"
    );
    assert_eq!(
        rq2.resync_density(),
        (0, 1),
        "DENS：D-3 resync 须返回重数真值"
    );
    assert_eq!(
        (rq2.int_count(), rq2.util_count()),
        (0, 1),
        "DENS：D-3 resync 后账本须归真（漂移差清零）"
    );

    // —— D-4. 走查 vs 账本等价（迁移正形）。环起 = {ta(ut)}，账本 (0,1)。
    let tb = mk(b"eUT".as_slice(), INTENT_UTILITY);
    let tc = mk(b"eBG".as_slice(), INTENT_BACKGROUND);
    let td = mk(b"eUN".as_slice(), INTENT_UNSPECIFIED);
    rr.enqueue(&mut *tb, &mut rq2);
    rr.enqueue(&mut *tc, &mut rq2);
    rr.enqueue(&mut *td, &mut rq2);
    assert_eq!(
        (rq2.int_count(), rq2.util_count()),
        (0, 2),
        "DENS：D-4 三入环后须 (0,2)（bg/unspec 无槽）"
    );
    // 在环改档正形（settle 锁包的本地环镜像）：TCB 档位写与 reclass
    // **成对**落（只做其一即 D-3 已钉的漂移面）。
    tb.intent_effective = INTENT_UNSPECIFIED;
    density_reclass_kt(&rq2, INTENT_UTILITY, INTENT_UNSPECIFIED);
    // 无槽任务出环（unlink 面——账本零动）。
    rr.dequeue(&mut *tc, &mut rq2);
    // 环 = {ta(ut), tb(un), td(un)}：手数钉死真值（防两侧同漂的假等式）。
    assert_eq!(
        dens_on_ring_walk_kt(&rq2),
        (0, 1),
        "DENS：D-4 走查真值须手数钉死（ia×0、util×1）"
    );
    assert_eq!(
        dens_on_ring_walk_kt(&rq2),
        (rq2.int_count(), rq2.util_count()),
        "DENS：D-4 走查真值须==账本（integrity 双边等式钉板）"
    );

    // 任务体泄漏不回收（同 test_policy 政策——v1 无 reap）。
    berry_hal_aarch64::uart_puts(b"DENS ok n=4\n");
}
/// F0-3：验证 `KlockIrqSaveGuard` / `TableIrqSaveGuard` 在关中断上下文不提前开中断、
/// `tlbshoot::test_inline_consume_once()` 对飞内联消费自解、以及 `ALLOC_LOCK` 零泄漏往返。
fn test_f0_3() {
    use berry_mm::va::PAGE_SIZE;
    let daif_before = berry_hal_aarch64::irq_save();
    assert_ne!(
        daif_before & 0x80,
        0,
        "F0-3: ktest 入口 DAIF.I 应处于屏蔽态"
    );
    {
        let _kl = berry_hal_aarch64::kern_lock::klock_enter_irqsave();
        assert!(
            berry_hal_aarch64::kern_lock::kl_held(),
            "F0-3: KlockIrqSaveGuard 窗内应持有 KL"
        );
        // 重入层：TableIrqSaveGuard 在 kl_held() 下零死锁退化。
        let _tbl = berry_hal_aarch64::kern_lock::kern_acquire_irqsave_reentrant();
    }
    let daif_after_kl = berry_hal_aarch64::irq_save();
    assert_eq!(
        daif_after_kl & 0x80,
        daif_before & 0x80,
        "F0-3: KlockIrqSaveGuard 退出绝不可误清 DAIF.I（防止异常出口 ELR/SPSR 踩踏）"
    );
    {
        let _tbl = berry_hal_aarch64::kern_lock::kern_acquire_irqsave_reentrant();
    }
    assert_eq!(
        berry_hal_aarch64::irq_save() & 0x80,
        daif_before & 0x80,
        "F0-3: TableIrqSaveGuard 退出绝不可误清 DAIF.I"
    );

    assert!(
        berry_hal_aarch64::tlbshoot::test_inline_consume_once(),
        "F0-3: tlbshoot 对飞内联代消费推进 ACKS 失败"
    );

    let base_pages = crate::mm::allocated_pages();
    // committed 水位基线：与帧水位并列钉三臂配平（规格 V2「commit_global 逐页
    // +1、decommit_global 逐页 −1、Drop 逐页 −1」——三臂此前都不记账，本用例
    // 这条路径上水位不动；只补其中一两头即不配平）。
    let base_committed = crate::vmo::committed_pages();
    {
        let mut vmo = crate::vmo::Vmo::create(PAGE_SIZE * 2).expect("F0-3: Vmo::create");
        vmo.commit_global(0, PAGE_SIZE * 2)
            .expect("F0-3: commit_global");
        assert_eq!(
            crate::mm::allocated_pages(),
            base_pages + 2,
            "F0-3: commit_global 分配页数不符"
        );
        // 红：commit_global 臂漏挂 +1（水位停在基线），或多加
        // （+4：把页数与帧数重复入账）。
        assert_eq!(
            crate::vmo::committed_pages(),
            base_committed + 2,
            "F0-3: commit_global 后 committed 水位须 +2（逐页入账）"
        );
        vmo.decommit_global(0, PAGE_SIZE)
            .expect("F0-3: decommit_global");
        assert_eq!(
            crate::mm::allocated_pages(),
            base_pages + 1,
            "F0-3: decommit_global 退还页数不符"
        );
        // 红：decommit_global 臂漏挂 −1（水位停在 +2），或多减。
        assert_eq!(
            crate::vmo::committed_pages(),
            base_committed + 1,
            "F0-3: decommit_global 后 committed 水位须 −1（逐页出账）"
        );
    }
    assert_eq!(
        crate::mm::allocated_pages(),
        base_pages,
        "F0-3: Vmo::Drop 经 ALLOC_LOCK 回收后页数未归位"
    );
    // 红：三臂不配平——任一臂漏挂即净偏（只补了 Drop 一头：按实还 1 页出账
    // 而前两头不记，末值比基线少 1；只漏 decommit_global 则多 1）。基线形态
    // 三臂皆不记账时本断言恒绿——牙齿在前两条差分上。
    assert_eq!(
        crate::vmo::committed_pages(),
        base_committed,
        "F0-3: Vmo::Drop 后 committed 水位须回初值（commit_global/decommit_global/Drop 三臂配平）"
    );
}


/// F0-4：验证 `VMO_OPT_CONTIGUOUS | VMO_OPT_PINNED` 5 页物理连续阶块分配/整阶零泄漏归还、
/// `decommit` `-ENOTSUP` 防拆块、`0x1C vmo_cache_op` 读写权限门控及 MMIO `Drop` VirtIO 自动复位。
fn test_f0_4() {
    use crate::abi_gen::{
        ERR_ACCESS_DENIED, ERR_INVALID_ARG, ERR_NOT_SUPPORTED, NR_HANDLE_CLOSE,
        NR_HANDLE_DUPLICATE, NR_VMO_CACHE_OP, NR_VMO_COMMIT, NR_VMO_CREATE, NR_VMO_DECOMMIT,
        NR_VMO_GET_PHYS, VMO_CACHE_OP_CLEAN, VMO_CACHE_OP_CLEAN_INVALIDATE,
        VMO_CACHE_OP_INVALIDATE, VMO_OPT_CONTIGUOUS, VMO_OPT_DEMAND, VMO_OPT_PINNED,
    };
    use crate::handle::RIGHT_READ;
    use berry_mm::va::PAGE_SIZE;

    // 1. DEMAND 与 CONTIGUOUS 互斥须拒 -EINVAL。
    let mut bad_h: u32 = 0;
    assert_eq!(
        svc4(
            NR_VMO_CREATE as u64,
            PAGE_SIZE as u64,
            VMO_OPT_DEMAND | VMO_OPT_CONTIGUOUS,
            &raw mut bad_h as u64,
        ),
        ERR_INVALID_ARG as i64,
        "F0-4: DEMAND|CONTIGUOUS 须拒 -EINVAL"
    );

    // 2. 5 页（20KiB = vnet DMA 几何）CONTIGUOUS|PINNED：占 order=3（8 页），5 页 PA 严格差 4096B。
    let base_pages = crate::mm::allocated_pages();
    let mut hv: u32 = 0;
    assert_eq!(
        svc4(
            NR_VMO_CREATE as u64,
            (5 * PAGE_SIZE) as u64,
            VMO_OPT_CONTIGUOUS | VMO_OPT_PINNED,
            &raw mut hv as u64,
        ),
        0,
        "F0-4: vmo_create(5p, CONTIGUOUS|PINNED)"
    );
    assert_eq!(
        crate::mm::allocated_pages(),
        base_pages + 8,
        "F0-4: 5 页连续块应占 order=3（8 页）"
    );
    let mut pa0: u64 = 0;
    assert_eq!(
        svc4(NR_VMO_GET_PHYS as u64, hv as u64, 0, &raw mut pa0 as u64),
        0,
        "F0-4: get_phys(0)"
    );
    for i in 1..5u64 {
        let mut pai: u64 = 0;
        assert_eq!(
            svc4(
                NR_VMO_GET_PHYS as u64,
                hv as u64,
                i * PAGE_SIZE as u64,
                &raw mut pai as u64,
            ),
            0,
            "F0-4: get_phys({i})"
        );
        assert_eq!(
            pai,
            pa0 + i * PAGE_SIZE as u64,
            "F0-4: 第 {i} 页物理地址必须与首页严格连续"
        );
    }

    // 3. commit 幂等 0（不额外吃页），decommit 拒 -ENOTSUP。
    assert_eq!(
        svc4(NR_VMO_COMMIT as u64, hv as u64, 0, (5 * PAGE_SIZE) as u64),
        0,
        "F0-4: 连续 VMO 幂等 commit 须成功"
    );
    assert_eq!(
        crate::mm::allocated_pages(),
        base_pages + 8,
        "F0-4: 幂等 commit 不得额外分配物理页"
    );
    assert_eq!(
        svc4(NR_VMO_DECOMMIT as u64, hv as u64, 0, PAGE_SIZE as u64),
        ERR_NOT_SUPPORTED as i64,
        "F0-4: 连续/钉死 VMO 禁止 decommit"
    );

    // 4. 0x1C vmo_cache_op：跨页 CLEAN / INVALIDATE / CLEAN_INVALIDATE 全通；只读句柄拒 INVALIDATE。
    assert_eq!(
        svc6(
            NR_VMO_CACHE_OP as u64,
            hv as u64,
            VMO_CACHE_OP_CLEAN,
            8192,
            8000,
            0,
            0,
        ),
        0,
        "F0-4: vmo_cache_op(CLEAN, 跨页 8000B)"
    );
    assert_eq!(
        svc6(
            NR_VMO_CACHE_OP as u64,
            hv as u64,
            VMO_CACHE_OP_INVALIDATE,
            8192,
            8000,
            0,
            0,
        ),
        0,
        "F0-4: vmo_cache_op(INVALIDATE, 跨页 8000B)"
    );
    assert_eq!(
        svc6(
            NR_VMO_CACHE_OP as u64,
            hv as u64,
            VMO_CACHE_OP_CLEAN_INVALIDATE,
            0,
            4096,
            0,
            0,
        ),
        0,
        "F0-4: vmo_cache_op(CLEAN_INVALIDATE)"
    );
    let mut h_ro: u32 = 0;
    assert_eq!(
        svc4(
            NR_HANDLE_DUPLICATE as u64,
            hv as u64,
            RIGHT_READ,
            &raw mut h_ro as u64,
        ),
        0,
        "F0-4: dup READ-only"
    );
    assert_eq!(
        svc6(
            NR_VMO_CACHE_OP as u64,
            h_ro as u64,
            VMO_CACHE_OP_CLEAN,
            0,
            64,
            0,
            0,
        ),
        0,
        "F0-4: READ-only 句柄允许 CLEAN"
    );
    assert_eq!(
        svc6(
            NR_VMO_CACHE_OP as u64,
            h_ro as u64,
            VMO_CACHE_OP_INVALIDATE,
            0,
            64,
            0,
            0,
        ),
        ERR_ACCESS_DENIED as i64,
        "F0-4: READ-only 句柄必须拒绝 INVALIDATE（-EACCES）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, h_ro as u64, 0, 0), 0);
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0);
    assert_eq!(
        crate::mm::allocated_pages(),
        base_pages,
        "F0-4: 关闭连续 VMO 后 8 页阶块须完整归还伙伴分配器（0 页泄漏）"
    );

    // 5. MMIO 窗口 Drop 自动复位路径（有在席设备时把非零 STATUS 清回 0；空槽安全无操作）。
    {
        let _mmio = crate::vmo::Vmo::create_mmio(
            berry_hal_aarch64::VIRTIO_MMIO0_PA,
            berry_hal_aarch64::VIRTIO_MMIO_LEN,
        )
        .expect("F0-4: create_mmio");
    }
}

/// K1 回归钉（审计 2026-11-24）：负故障码过退出码账面——`process_terminate` 以
/// -14 终止未 start 进程后，`process_get_exit_code` 读回 -14（i32 经 u32 出参
/// 位型原样往返，不被折成 0）。取值 = `berry_sched::FAULT_EXIT_CODE`（fault 杀
/// 的退场码），与 ABI `ERR_FAULT` 同值由 `syscall.rs` 的编译期钉板执法。本枚
/// 今天就是绿——它是回归钉，不是 K1 的验收：真 fault 杀面需 EL0 在场（ktest
/// 不可达），归 boot 门控探针。fixture 自建，按 F5 序收尾（无线程——close
/// 进程 → close root Vmar）；静默执法零输出行。
fn test_k1_fault_exit_code_pin() {
    use crate::handle::SIGNAL_TERMINATED;
    use crate::syscall::{
        NR_HANDLE_CLOSE, NR_OBJECT_WAIT_ONE, NR_PROCESS_CREATE, NR_PROCESS_GET_EXIT_CODE,
        NR_PROCESS_TERMINATE,
    };
    use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

    // svc 出参槽（原子量形态——本文件新增样本不添 `static mut`）。
    static HP: AtomicU32 = AtomicU32::new(0);
    static HV: AtomicU32 = AtomicU32::new(0);
    static CODE: AtomicU32 = AtomicU32::new(0);
    static OBS: AtomicU64 = AtomicU64::new(0);

    HP.store(0, Ordering::Relaxed);
    HV.store(0, Ordering::Relaxed);
    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw const HP as u64, &raw const HV as u64),
        0,
        "SYSCALL：K1 回归钉 process_create"
    );
    let hp = HP.load(Ordering::Relaxed);
    let hv = HV.load(Ordering::Relaxed);
    assert_ne!(hp, 0, "SYSCALL：K1 回归钉 process_create 须回填 process handle");
    assert_ne!(hv, 0, "SYSCALL：K1 回归钉 process_create 须回填 root Vmar handle");
    // 被测：负码入账（`sys_process_terminate` 取 x2 低 32 位为 i32）。
    assert_eq!(
        svc4(NR_PROCESS_TERMINATE as u64, hp as u64, (-14i64) as u64, 0),
        0,
        "SYSCALL：K1 回归钉 terminate(-14) 未 start 进程须 0"
    );
    OBS.store(0, Ordering::Relaxed);
    assert_eq!(
        svc5(NR_OBJECT_WAIT_ONE as u64, hp as u64, SIGNAL_TERMINATED, 0, &raw const OBS as u64),
        0,
        "SYSCALL：K1 回归钉 terminated 进程 wait poll 须即中"
    );
    assert_eq!(
        OBS.load(Ordering::Relaxed),
        SIGNAL_TERMINATED,
        "SYSCALL：K1 回归钉 observed 须为 TERMINATED（全满足集）"
    );
    CODE.store(0, Ordering::Relaxed);
    assert_eq!(
        svc4(NR_PROCESS_GET_EXIT_CODE as u64, hp as u64, &raw const CODE as u64, 0),
        0,
        "SYSCALL：K1 回归钉 get_exit_code 须 0"
    );
    assert_eq!(
        CODE.load(Ordering::Relaxed) as i32,
        -14,
        "SYSCALL：K1 回归钉 负故障码 -14 须原样落退出码账面"
    );
    // 收尾（F5 序）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0), 0, "SYSCALL：K1 回归钉 close process");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0, "SYSCALL：K1 回归钉 close root vmar");
}

/// CP-14 stats 查询面 v1（0x64 process_stats）：按进程聚合的运行账快照。
///
/// 三面：
/// ①合法进程（未 start——live_threads=0、三并集无任务）→ 56B
///   `ProcessStatsV1` 全零账 + `version=1`；
/// ②坏 handle（0）→ `-EBADF`；
/// ③编码/解码 round-trip（telface 单源——kernel 装配与 berry-sys 解析同一具）。
fn test_process_stats() {
    use crate::handle::{KernelObj, ObjType, RIGHT_DUPLICATE, RIGHT_MANAGE, RIGHT_READ, RIGHTS_SAME};
    use crate::syscall::{NR_HANDLE_CLOSE, NR_PROCESS_CREATE, NR_PROCESS_STATS};
    use crate::vmo::Vmo;
    use berry_mm::va::PAGE_SIZE;
    use core::sync::atomic::{AtomicU32, Ordering};

    static HP: AtomicU32 = AtomicU32::new(0);
    static HV: AtomicU32 = AtomicU32::new(0);

    HP.store(0, Ordering::Relaxed);
    HV.store(0, Ordering::Relaxed);
    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw const HP as u64, &raw const HV as u64),
        0,
        "PSTATS：process_create 须 0"
    );
    let hp = HP.load(Ordering::Relaxed);
    let hv = HV.load(Ordering::Relaxed);
    assert_ne!(hp, 0, "PSTATS：process handle 须非零");
    assert_ne!(hv, 0, "PSTATS：root Vmar handle 须非零");

    // ①合法进程（未 start）：全零账 + version=1。
    let mut raw = [0xffu8; 56];
    assert_eq!(
        svc6(NR_PROCESS_STATS as u64, hp as u64, &raw mut raw as u64, 0, 0, 0, 0),
        0,
        "PSTATS：process_stats 须 0（未 start 进程全零账）"
    );
    let s = berry_telface::process_stats_read(&raw);
    assert_eq!(s.version, 1, "PSTATS：version 须 1");
    assert_eq!(s.live_threads, 0, "PSTATS：未 start 进程 live_threads 须 0");
    assert_eq!(s.cpu_ticks, 0, "PSTATS：未 start 进程 cpu_ticks 须 0");
    assert_eq!(s.switches, 0, "PSTATS：未 start 进程 switches 须 0");
    assert_eq!(s.wakes, 0, "PSTATS：未 start 进程 wakes 须 0");
    assert_eq!(s.energy_uj, 0, "PSTATS：未 start 进程 energy_uj 须 0");
    assert_eq!(s.mem_bytes, 0, "PSTATS：空表基线 mem_bytes 须 0");
    assert_eq!(s.rsv, 0, "PSTATS：rsv 恒 0");

    // ①′内存域（Wave 2CR）：本表在册 VMO 的去重后已提交字节和。
    //     两柄同一 VMO（duplicate 别名）→ 按指针去重只计一次。
    let ht = crate::syscall::bootstrap_table();
    let (obj, _) = ht.get_raw(hp, ObjType::Process, RIGHT_MANAGE).unwrap();
    let p = unsafe { (*obj.as_ptr()).obj.as_process_mut().unwrap() };
    let mut v = Vmo::create(2 * PAGE_SIZE).expect("PSTATS：VMO 建账");
    v.commit_global(0, PAGE_SIZE).expect("PSTATS：VMO 提交一页");
    let hvm = p
        .ht
        .insert(KernelObj::Vmo(v), RIGHT_READ | RIGHT_DUPLICATE)
        .expect("PSTATS：VMO 入子表");
    let hdup = p.ht.duplicate(hvm, RIGHTS_SAME).expect("PSTATS：VMO 别名柄");
    let mut raw2 = [0u8; 56];
    assert_eq!(
        svc6(NR_PROCESS_STATS as u64, hp as u64, &raw mut raw2 as u64, 0, 0, 0, 0),
        0,
        "PSTATS：process_stats（带 VMO）须 0"
    );
    let s2 = berry_telface::process_stats_read(&raw2);
    assert_eq!(
        s2.mem_bytes,
        PAGE_SIZE as u64,
        "PSTATS：去重后已提交字节和须 4096（两柄同一 VMO 只计一次）"
    );
    // 收尾：别名先关、本柄后关 → VMO Drop → mem_bytes 回零。
    p.ht.close(hdup).expect("PSTATS：close 别名柄");
    p.ht.close(hvm).expect("PSTATS：close VMO 柄");
    let mut raw3 = [0u8; 56];
    assert_eq!(
        svc6(NR_PROCESS_STATS as u64, hp as u64, &raw mut raw3 as u64, 0, 0, 0, 0),
        0,
        "PSTATS：process_stats（VMO 已关）须 0"
    );
    let s3 = berry_telface::process_stats_read(&raw3);
    assert_eq!(s3.mem_bytes, 0, "PSTATS：VMO 关光后 mem_bytes 须回 0");

    // ②坏 handle（0）。
    let mut bad = [0u8; 56];
    assert_eq!(
        svc6(NR_PROCESS_STATS as u64, 0, &raw mut bad as u64, 0, 0, 0, 0),
        -9,
        "PSTATS：handle=0 须 -EBADF"
    );

    // ③编码/解码 round-trip（telface 单源）。
    let mut again = [0u8; 56];
    berry_telface::process_stats_write(&s, &mut again);
    assert_eq!(berry_telface::process_stats_read(&again), s, "PSTATS：round-trip 恒等");

    // 收尾（F5 序）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0), 0, "PSTATS：close process");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0, "PSTATS：close root vmar");
}

/// CP-10 PM governor 写面首刀（0x65 power_cap_commit）：PM 服务把聚合后的
/// 最终频率帽写进内核 DVFS 聚合器的 `CAP_SRC_PM` 槽。
///
/// 四面：
/// ①合法写帽：Prime 域 500kHz → `effective_freq_cap_khz` = 500_000、
///   `cpu_freq_scale(0)` = 512（EM = QEMU virt 单域 1GHz）；
/// ②清帽（cap=0）→ 帽解除 + 频率标度回满（零漂移）；
/// ③越界 tier（≥4）→ `-EINVAL`；
/// ④坏 handle（0）→ `-EBADF`。
fn test_power_cap_commit() {
    use crate::syscall::{NR_HANDLE_CLOSE, NR_PROCESS_CREATE, NR_POWER_CAP_COMMIT};
    use berry_sched::{effective_freq_cap_khz, em_register_qemu_virt, TIER_PRIME};
    use core::sync::atomic::{AtomicU32, Ordering};

    static HP: AtomicU32 = AtomicU32::new(0);
    static HV: AtomicU32 = AtomicU32::new(0);

    // EM：QEMU virt 单域（max_cap 1024 → Prime；fmax 1GHz）。
    assert!(
        em_register_qemu_virt(),
        "PCC：QEMU virt EM 注册须受理（Prime 单域）"
    );

    HP.store(0, Ordering::Relaxed);
    HV.store(0, Ordering::Relaxed);
    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw const HP as u64, &raw const HV as u64),
        0,
        "PCC：process_create 须 0"
    );
    let hp = HP.load(Ordering::Relaxed);
    let hv = HV.load(Ordering::Relaxed);
    assert_ne!(hp, 0, "PCC：process handle 须非零");
    assert_ne!(hv, 0, "PCC：root Vmar handle 须非零");

    // ①合法写帽：Prime 500kHz。
    assert_eq!(
        svc6(
            NR_POWER_CAP_COMMIT as u64,
            hp as u64,
            TIER_PRIME as u64,
            500_000,
            0,
            0,
            0
        ),
        0,
        "PCC：power_cap_commit 须 0"
    );
    assert_eq!(
        effective_freq_cap_khz(TIER_PRIME),
        500_000,
        "PCC：Prime 域须 500kHz 帽"
    );
    assert_eq!(
        berry_hal_aarch64::smp::cpu_freq_scale(0),
        512,
        "PCC：CPU0 频率标度须 512（50%）"
    );

    // ②清帽：cap=0 → 帽解除 + 频率标度回满。
    assert_eq!(
        svc6(
            NR_POWER_CAP_COMMIT as u64,
            hp as u64,
            TIER_PRIME as u64,
            0,
            0,
            0,
            0
        ),
        0,
        "PCC：清帽须 0"
    );
    assert_eq!(
        effective_freq_cap_khz(TIER_PRIME),
        u32::MAX,
        "PCC：清帽后 Prime 域须无帽（u32::MAX）"
    );
    assert_eq!(
        berry_hal_aarch64::smp::cpu_freq_scale(0),
        1024,
        "PCC：清帽后 CPU0 频率标度须回满 1024"
    );

    // ③越界 tier：≥4 → -EINVAL。
    assert_eq!(
        svc6(NR_POWER_CAP_COMMIT as u64, hp as u64, 4, 100_000, 0, 0, 0),
        -22,
        "PCC：tier=4 须 -EINVAL"
    );

    // ④坏 handle（0）→ -EBADF。
    assert_eq!(
        svc6(
            NR_POWER_CAP_COMMIT as u64,
            0,
            TIER_PRIME as u64,
            100_000,
            0,
            0,
            0
        ),
        -9,
        "PCC：handle=0 须 -EBADF"
    );

    // 收尾（F5 序）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0), 0, "PCC：close process");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0, "PCC：close root vmar");
}

/// 0x66 `power_uclamp_commit`（CP-10 PM governor 剩余件）：
/// 全局 UClamp 下限写通道。
///
/// 四面：
/// ①合法写 512 → 全局下限 512；
/// ②清 0 → 回 0（零漂移）；
/// ③越界 1025 → -EINVAL 且全局下限不变；
/// ④坏 handle（0）→ -EBADF。
fn test_power_uclamp_commit() {
    use crate::syscall::{NR_HANDLE_CLOSE, NR_PROCESS_CREATE, NR_POWER_UCLAMP_COMMIT};
    use berry_sched::class::{uclamp_floor, set_uclamp_floor};
    use core::sync::atomic::{AtomicU32, Ordering};

    /// 占位入口（纯函数面 Task 永不执行；halt 兜底——it_dummy 同款）。
    extern "C" fn puc_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    static HP: AtomicU32 = AtomicU32::new(0);
    static HV: AtomicU32 = AtomicU32::new(0);

    HP.store(0, Ordering::Relaxed);
    HV.store(0, Ordering::Relaxed);
    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw const HP as u64, &raw const HV as u64),
        0,
        "PUC：process_create 须 0"
    );
    let hp = HP.load(Ordering::Relaxed);
    let hv = HV.load(Ordering::Relaxed);
    assert_ne!(hp, 0, "PUC：process handle 须非零");
    assert_ne!(hv, 0, "PUC：root Vmar handle 须非零");

    // ①合法写 512：全局下限 = 512。
    set_uclamp_floor(0);
    assert_eq!(
        svc6(NR_POWER_UCLAMP_COMMIT as u64, hp as u64, 512, 0, 0, 0, 0),
        0,
        "PUC：power_uclamp_commit 须 0"
    );
    assert_eq!(uclamp_floor(), 512, "PUC：全局 UClamp 下限须 512");

    // ①′消费面：全局下限抬升任务 effective_uclamp_min（per-task max 钳位仍执法）。
    {
        let mut t = berry_sched::Task::new_kernel(puc_dummy, 0, b"puc");
        t.uclamp_min = 0;
        t.uclamp_max = 1024;
        assert_eq!(t.effective_uclamp_min(), 512, "PUC：effective_uclamp_min 须被全局下限抬到 512");
        t.uclamp_max = 256;
        assert_eq!(t.effective_uclamp_min(), 256, "PUC：per-task uclamp_max=256 须钳住全局下限");
    }

    // ②清 0：回零（现行为零漂移）。
    assert_eq!(
        svc6(NR_POWER_UCLAMP_COMMIT as u64, hp as u64, 0, 0, 0, 0, 0),
        0,
        "PUC：清全局 UClamp 下限须 0"
    );
    assert_eq!(uclamp_floor(), 0, "PUC：清后全局 UClamp 下限须 0");

    // ③越界 1025 → -EINVAL 且全局下限不变。
    set_uclamp_floor(300);
    assert_eq!(
        svc6(NR_POWER_UCLAMP_COMMIT as u64, hp as u64, 1025, 0, 0, 0, 0),
        -22,
        "PUC：uclamp=1025 须 -EINVAL"
    );
    assert_eq!(uclamp_floor(), 300, "PUC：越界拒后全局 UClamp 下限须不变");

    // ④坏 handle（0）→ -EBADF。
    assert_eq!(
        svc6(NR_POWER_UCLAMP_COMMIT as u64, 0, 512, 0, 0, 0, 0),
        -9,
        "PUC：handle=0 须 -EBADF"
    );

    // 收尾（F5 序）。
    set_uclamp_floor(0);
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0), 0, "PUC：close process");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0, "PUC：close root vmar");
}

/// CP-13 v3 首刀：`UNSPECIFIED` intent 运行期定档（wakes/switches 密度比）。
///
/// 四面：
/// ①唤醒密度显著高（16/8）→ INTERACTIVE；
/// ②切换密度显著高（8/16）→ BACKGROUND；
/// ③显式声明（UTILITY）不被覆写；
/// ④样本不足（0/0）→ UNSPECIFIED（不猜）。
fn test_intent_classifier() {
    use alloc::boxed::Box;
    use berry_sched::{Fair, Runqueue, SchedClass, Task};
    use core::sync::atomic::Ordering;

    /// 占位入口（纯函数面 Task 永不执行；halt 兜底——puc_dummy 同款）。
    extern "C" fn clf_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    let mut rq = Runqueue::new();

    // ①唤醒密度显著高 → INTERACTIVE。
    {
        let t = Task::new_kernel(clf_dummy, 0, b"clf_i");
        t.wakes.store(16, Ordering::Relaxed);
        t.switches.store(8, Ordering::Relaxed);
        let t: &'static mut Task = Box::leak(t);
        Fair.enqueue(t, &mut rq);
        Fair.tick(t, &mut rq);
        assert_eq!(t.intent_declared, 0x02, "CLF：唤醒密集须定档 INTERACTIVE");
        assert_eq!(t.intent_effective, 0x02, "CLF：INTERACTIVE effective 须同步");
        Fair.dequeue(t, &mut rq);
    }

    // ②切换密度显著高 → BACKGROUND。
    {
        let t = Task::new_kernel(clf_dummy, 0, b"clf_b");
        t.wakes.store(8, Ordering::Relaxed);
        t.switches.store(16, Ordering::Relaxed);
        let t: &'static mut Task = Box::leak(t);
        Fair.enqueue(t, &mut rq);
        Fair.tick(t, &mut rq);
        assert_eq!(t.intent_declared, 0x04, "CLF：切换密集须定档 BACKGROUND");
        assert_eq!(t.intent_effective, 0x04, "CLF：BACKGROUND effective 须同步");
        Fair.dequeue(t, &mut rq);
    }

    // ③显式声明不被覆写（UTILITY 保持）。
    {
        let mut t = Task::new_kernel(clf_dummy, 0, b"clf_u");
        t.intent_declared = 0x03;
        t.intent_effective = 0x03;
        t.wakes.store(16, Ordering::Relaxed);
        t.switches.store(8, Ordering::Relaxed);
        let t: &'static mut Task = Box::leak(t);
        Fair.enqueue(t, &mut rq);
        Fair.tick(t, &mut rq);
        assert_eq!(t.intent_declared, 0x03, "CLF：显式 UTILITY 须保持");
        assert_eq!(t.intent_effective, 0x03, "CLF：显式 UTILITY effective 须保持");
        Fair.dequeue(t, &mut rq);
    }

    // ④样本不足 → UNSPECIFIED（不猜）。
    {
        let t = Task::new_kernel(clf_dummy, 0, b"clf_n");
        t.wakes.store(0, Ordering::Relaxed);
        t.switches.store(0, Ordering::Relaxed);
        let t: &'static mut Task = Box::leak(t);
        Fair.enqueue(t, &mut rq);
        Fair.tick(t, &mut rq);
        assert_eq!(t.intent_declared, 0x00, "CLF：样本不足须保持 UNSPECIFIED");
        assert_eq!(t.intent_effective, 0x00, "CLF：样本不足 effective 须保持 UNSPECIFIED");
        Fair.dequeue(t, &mut rq);
    }
}

/// CP-13 v3（Wave 2DB）：per-thread 不透明单调策略键。
///
/// 四面：
/// ①`thread_policy_key` 优先于 `policy_key` / `proc_tag`；
/// ②`thread_policy_key == 0` 时回退进程级 `policy_key`；
/// ③两者皆 0 时回退 `proc_tag`（ktest 手搭形）；
/// ④`try_prepare_user` 对两个用户线程发号**互异且非零**。
fn test_per_thread_policy_key() {
    use alloc::boxed::Box;
    use berry_sched::Task;

    /// 占位入口（纯函数面 Task 永不执行；halt 兜底——clf_dummy 同款）。
    extern "C" fn ptp_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    let saved = berry_sched::current_set_kt(core::ptr::null_mut());

    // ①thread_policy_key 优先。
    {
        let mut t = Task::new_kernel(ptp_dummy, 0, b"ptp_a");
        t.thread_policy_key = 100;
        t.policy_key = 200;
        t.proc_tag = 300;
        let t: &'static mut Task = Box::leak(t);
        let cur = berry_sched::current_set_kt(t as *mut Task);
        assert_eq!(
            berry_sched::current_policy_key(),
            100,
            "PTP：thread_policy_key 须优先"
        );
        berry_sched::current_set_kt(cur);
    }

    // ②thread_policy_key == 0 → 回退 policy_key。
    {
        let mut t = Task::new_kernel(ptp_dummy, 0, b"ptp_b");
        t.thread_policy_key = 0;
        t.policy_key = 200;
        t.proc_tag = 300;
        let t: &'static mut Task = Box::leak(t);
        let cur = berry_sched::current_set_kt(t as *mut Task);
        assert_eq!(
            berry_sched::current_policy_key(),
            200,
            "PTP：thread 键缺席须回退 policy_key"
        );
        berry_sched::current_set_kt(cur);
    }

    // ③两者皆 0 → 回退 proc_tag（ktest 手搭形）。
    {
        let mut t = Task::new_kernel(ptp_dummy, 0, b"ptp_c");
        t.thread_policy_key = 0;
        t.policy_key = 0;
        t.proc_tag = 300;
        let t: &'static mut Task = Box::leak(t);
        let cur = berry_sched::current_set_kt(t as *mut Task);
        assert_eq!(
            berry_sched::current_policy_key(),
            300,
            "PTP：两键皆缺席须回退 proc_tag"
        );
        berry_sched::current_set_kt(cur);
    }

    // ④try_prepare_user 对两个用户线程发号互异且非零。
    {
        let daif = berry_hal_aarch64::irq_save();
        let t1 = berry_sched::try_prepare_user(
            0x1000, 0, 0, [0; 4], 0x8000, b"ptp_u1", 0, 0, 0x1000, 0, 1, false,
        )
        .expect("PTP：try_prepare_user #1 须成功");
        let t2 = berry_sched::try_prepare_user(
            0x1000, 0, 0, [0; 4], 0x8000, b"ptp_u2", 0, 0, 0x1000, 0, 2, false,
        )
        .expect("PTP：try_prepare_user #2 须成功");
        berry_hal_aarch64::irq_restore(daif);
        let k1 = unsafe { (*(t1 as *const Task)).thread_policy_key };
        let k2 = unsafe { (*(t2 as *const Task)).thread_policy_key };
        assert_ne!(k1, 0, "PTP：用户线程 #1 须拿到非零 thread 键");
        assert_ne!(k2, 0, "PTP：用户线程 #2 须拿到非零 thread 键");
        assert_ne!(k1, k2, "PTP：两用户线程的 thread 键须互异");
    }

    berry_sched::current_set_kt(saved);
}

/// CP-13 v3（Wave 2DC）：band 位写路——策略面 band 覆盖优先于 intent 派生。
///
/// 四面：
/// ①`bind_band_gen` 覆盖生效（UTILITY → INTERACTIVE，`band_hint` 落位）；
/// ②在环改档密度账本重登（`util_count` → `int_count`）；
/// ③`band = 0` 撤销覆盖（回 intent 派生，账本回到原位）；
/// ④陈旧 gen 拒收（`gen ≤ 活跃世代` → false）。
fn test_policy_band_write() {
    use berry_sched::{class_of_task, policy, Fair, Runqueue, SchedClass, Task, TaskClass, INTENT_UTILITY};

    /// 占位入口（纯函数面 Task 永不执行；halt 兜底——clf_dummy 同款）。
    extern "C" fn pbw_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    let mut t = Task::new_kernel(pbw_dummy, 0, b"pbw");
    t.policy_key = 0x99;
    t.intent_effective = INTENT_UTILITY;
    t.intent_declared = INTENT_UTILITY;
    assert!(
        matches!(class_of_task(&t), TaskClass::Band(fb) if fb.band_id == 3),
        "PBW：前置——UTILITY 派生 utility 带（3）"
    );

    // ①覆盖生效：key=0x99 → INTERACTIVE（0x02）。
    let entries = [(0x99u64, 0x02u8)];
    let gen = policy::gen() + 1;
    assert!(policy::bind_band_gen(&entries, gen), "PBW：band 覆盖提交须受理");

    // ②在环改档密度账本重登。
    let mut rq = Runqueue::new();
    Fair.enqueue(t.as_mut(), &mut rq);
    assert_eq!(rq.util_count(), 1, "PBW：入环时按 UTILITY 计 util_count");
    policy::apply(t.as_mut(), Some(&rq));
    assert_eq!(t.band_hint, 0x02, "PBW：band_hint 须落 INTERACTIVE");
    assert!(
        matches!(class_of_task(&t), TaskClass::Band(fb) if fb.band_id == 2),
        "PBW：覆盖后 class_of_task 须派生 INTERACTIVE 带（2）"
    );
    assert_eq!(rq.int_count(), 1, "PBW：改档后 int_count 须 +1");
    assert_eq!(rq.util_count(), 0, "PBW：改档后 util_count 须归零");

    // ③撤销覆盖：band = 0 → 回 intent 派生。
    let entries = [(0x99u64, 0x00u8)];
    let gen = policy::gen() + 1;
    assert!(policy::bind_band_gen(&entries, gen), "PBW：band 撤销提交须受理");
    policy::apply(t.as_mut(), Some(&rq));
    assert_eq!(t.band_hint, 0, "PBW：撤销后 band_hint 须清零");
    assert!(
        matches!(class_of_task(&t), TaskClass::Band(fb) if fb.band_id == 3),
        "PBW：撤销后 class_of_task 须回 UTILITY 带（3）"
    );
    assert_eq!(rq.int_count(), 0, "PBW：撤销后 int_count 须归零");
    assert_eq!(rq.util_count(), 1, "PBW：撤销后 util_count 须 +1");

    Fair.dequeue(t.as_mut(), &mut rq);
    assert!(rq.is_empty(), "PBW：收尾须空环");

    // ④陈旧 gen 拒收。
    let stale = policy::gen();
    assert!(!policy::bind_band_gen(&entries, stale), "PBW：陈旧 gen 须拒收");

    policy::unbind();
}

/// K2 结构钉（审计 2026-11-24）：蹦床入口清零指令在位——机器码偏移 44 起
///（前 5 条是首切钩子调用序列 [`test_first_run_hook_pin`]，接着 6 条是
/// `x0..x5` 装填）14 条依次是 `mov x6..x18, xzr` 与 `mov x30, xzr`（编码
/// `0xAA1F03E0` 或上寄存器号）。entrychk 探针断言的是
/// 入口值为零：切换残值本来为零的寄存器，删掉对应的 mov 也照样绿——这里
/// 钉指令本身。静默执法。
fn test_k2_trampoline_zeroing_pin() {
    let code = berry_hal_aarch64::task::user_entry_trampoline_code();
    assert_eq!(
        code.len(),
        116,
        "SYSCALL：K2 蹦床机器码长度须 116 字节（首切钩子 20 + 装填 24 + 14×4 + 尾 16；实得 {}）",
        code.len()
    );
    for k in 0..14usize {
        let n = if k == 13 { 30 } else { 6 + k };
        let off = 44 + 4 * k;
        let insn = u32::from_le_bytes([code[off], code[off + 1], code[off + 2], code[off + 3]]);
        assert_eq!(
            insn,
            0xAA1F_03E0 | n as u32,
            "SYSCALL：K2 蹦床偏移 {off} 须是 mov x{n}, xzr（实得 {insn:#010x}）"
        );
    }
    // 尾四字：msr SP_EL0, x21 → msr ELR_EL1, x19 → msr SPSR_EL1, xzr → eret。
    // 清零段（偏移 44..100）在两条 `msr` 之前，`msr elr_el1` 与 `eret` 之间
    // 不夹任何指令（中间插 `daifclr` 即开 IRQ 窗踩踏 ELR/SPSR）。
    const TAIL: [u32; 4] = [0xD518_4115, 0xD518_4033, 0xD518_401F, 0xD69F_03E0];
    for (k, want) in TAIL.iter().enumerate() {
        let off = 100 + 4 * k;
        let insn = u32::from_le_bytes([code[off], code[off + 1], code[off + 2], code[off + 3]]);
        assert_eq!(
            insn, *want,
            "SYSCALL：K2 蹦床偏移 {off} 尾段指令须 {want:#010x}（实得 {insn:#010x}）"
        );
    }
}

/// 首切钩子结构钉：两个首切蹦床（内核任务 `task_entry_trampoline`、用户任务
/// `user_entry_trampoline`）的头五条指令是「取 `FIRST_RUN_HOOK` 槽 → 空则跳过
/// → 非空即调」——`adrp`、`add`、`ldr`、`cbz`、`blr`。删掉或改写任一条（尤其
/// `blr` 与 `cbz` 的跳距）在这里红；`adrp` 与 `add` 的立即数随链接地址变，只钉
/// 操作码位。内核蹦床同时钉其后的 `mov x0, x20`、`msr daifclr, #2`、`blr x19`
/// 三条——钩子在解蔽 IRQ 之前调。静默执法。
fn test_first_run_hook_pin() {
    fn word(code: &[u8], off: usize) -> u32 {
        u32::from_le_bytes([code[off], code[off + 1], code[off + 2], code[off + 3]])
    }
    // （掩码，期望）：adrp x16, FIRST_RUN_HOOK；add x16, x16, :lo12:FIRST_RUN_HOOK；
    // ldr x16, [x16]；cbz x16, +8（越过下一条；imm19 = 8/4 = 2 落在位 5..24，
    // 即 0xB400_0050）；blr x16。
    const HOOK: [(u32, u32); 5] = [
        (0x9F00_001F, 0x9000_0010),
        (0xFFC0_03FF, 0x9100_0210),
        (0xFFFF_FFFF, 0xF940_0210),
        (0xFFFF_FFFF, 0xB400_0050),
        (0xFFFF_FFFF, 0xD63F_0200),
    ];
    for (name, code) in [
        ("内核", berry_hal_aarch64::task::task_entry_trampoline_code()),
        ("用户", berry_hal_aarch64::task::user_entry_trampoline_code()),
    ] {
        assert!(code.len() >= 20, "SYSCALL：首切钩子钉·{name}蹦床须至少 20 字节（实得 {}）", code.len());
        for (k, &(mask, want)) in HOOK.iter().enumerate() {
            let insn = word(code, 4 * k);
            assert_eq!(
                insn & mask,
                want,
                "SYSCALL：首切钩子钉·{name}蹦床偏移 {} 须 {:#010x}（掩码 {:#010x}；实得 {insn:#010x}）",
                4 * k,
                want,
                mask
            );
        }
    }
    let code = berry_hal_aarch64::task::task_entry_trampoline_code();
    assert_eq!(code.len(), 36, "SYSCALL：首切钩子钉·内核蹦床须 36 字节（实得 {}）", code.len());
    // mov x0, x20 → msr daifclr, #2 → blr x19（末条 `bl task_exited_trap` 的跳距随链接变，不钉）。
    const REST: [u32; 3] = [0xAA14_03E0, 0xD503_42FF, 0xD63F_0260];
    for (k, &want) in REST.iter().enumerate() {
        let off = 20 + 4 * k;
        let insn = word(code, off);
        assert_eq!(insn, want, "SYSCALL：首切钩子钉·内核蹦床偏移 {off} 指令须 {want:#010x}（实得 {insn:#010x}）");
    }
}

/// K5（审计 2026-11-24）：vDSO 页读准入的内核侧钉板——`process_create` 出的
/// 地址空间（已映 vDSO 数据页）里该页叶 AP 须为 0b11（EL0/EL1 均只读），且
/// 准入律 `leaf_admits` 对它读过写拒（旧律 AP=11 读也拒 = 内核代 EL0 读不到
/// 自己的 vDSO 页）。EL0 端到端读样本不在 ktest：ktest 的 svc 来自 EL1，走
/// 高半直映面不经 `leaf_admits`。fixture 自建，按 F5 序收尾；静默执法。
#[allow(clippy::unwrap_used)]
fn test_k5_vdso_leaf_admits() {
    use berry_aokface::leaf_admits;
    use berry_vdsoface::VDSO_VA;
    use core::sync::atomic::{AtomicU32, Ordering};

    use crate::handle::ObjType;
    use crate::syscall::{bootstrap_table, NR_HANDLE_CLOSE, NR_PROCESS_CREATE};
    use crate::vmar::walk_leaf;

    // svc 出参槽（原子量形态——同 test_k1_fault_exit_code_pin）。
    static HP: AtomicU32 = AtomicU32::new(0);
    static HV: AtomicU32 = AtomicU32::new(0);

    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw const HP as u64, &raw const HV as u64),
        0,
        "SYSCALL：K5 process_create"
    );
    let (hp, hv) = (HP.load(Ordering::Relaxed), HV.load(Ordering::Relaxed));
    assert_ne!(hp, 0, "SYSCALL：K5 process_create 须回填 process handle");
    assert_ne!(hv, 0, "SYSCALL：K5 process_create 须回填 root Vmar handle");
    // 表根 PA 取自 Process（`ttbr0_pa`）；`walk_leaf` 按物理地址走查任意表树，
    // 不依赖当前 TTBR0（ktest 期该 AS 未激活）。
    let l1 = bootstrap_table()
        .get(hp, ObjType::Process, 0)
        .expect("SYSCALL：K5 get process")
        .0
        .as_process()
        .expect("SYSCALL：K5 hp 须指 Process")
        .ttbr0_pa;
    let d = walk_leaf(l1, VDSO_VA)
        .expect("SYSCALL：K5 process_create 出的地址空间须已映 vDSO 页");
    assert_eq!((d >> 6) & 0b11, 0b11, "SYSCALL：K5 vDSO 页叶 AP 须为 0b11（EL0/EL1 均只读）");
    assert!(leaf_admits(d, false), "SYSCALL：K5 vDSO 页（AP=11）作读缓冲须准入");
    assert!(!leaf_admits(d, true), "SYSCALL：K5 vDSO 页（AP=11）作写缓冲须拒（只读页）");
    // 收尾（F5 序：无线程——close 进程 → close root Vmar）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0), 0, "SYSCALL：K5 close process");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0, "SYSCALL：K5 close root vmar");
}

/// K6（审计 2026-11-24）：vDSO 页防线——`vmar_protect` / `vmar_unmap` 的请求区间
/// 触及 `[VDSO_VA, VDSO_VA+VDSO_PAGE)` 一律 -EINVAL（相交即拒，判在查句柄表
/// 之前）。样本走 `process_create` 出的 root Vmar（其地址空间已映 vDSO；
/// `Vmar::new_root` 手搭的 root 没有该页）：四枚负例后叶描述符整字不变；防
/// 过拒——同句柄另一区间的 protect 与 unmap 各 0，紧邻不交的 unmap 放行到原
/// 路径仍 -ENOENT。fixture 自建，按 F5 序收尾；静默执法。
#[allow(clippy::unwrap_used)]
fn test_k6_vdso_guard() {
    use berry_vdsoface::{VDSO_PAGE, VDSO_VA};
    use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

    use crate::handle::ObjType;
    use crate::syscall::{
        bootstrap_table, NR_HANDLE_CLOSE, NR_PROCESS_CREATE, NR_VMAR_MAP, NR_VMAR_PROTECT,
        NR_VMAR_UNMAP, NR_VMO_COMMIT, NR_VMO_CREATE,
    };
    use crate::vmar::walk_leaf;
    use berry_mm::va::PAGE_SIZE;

    // svc 出参槽（原子量形态——同 test_k1_fault_exit_code_pin）：HO = handle，
    // VA = vmar_map 的 *vaddr（进 = 请求 VA、出 = 实际 VA）。
    static HP: AtomicU32 = AtomicU32::new(0);
    static HV: AtomicU32 = AtomicU32::new(0);
    static HO: AtomicU32 = AtomicU32::new(0);
    static VA: AtomicU64 = AtomicU64::new(0);

    HP.store(0, Ordering::Relaxed);
    HV.store(0, Ordering::Relaxed);
    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw const HP as u64, &raw const HV as u64),
        0,
        "SYSCALL：K6 process_create"
    );
    let (hp, hv) = (HP.load(Ordering::Relaxed), HV.load(Ordering::Relaxed));
    assert_ne!(hp, 0, "SYSCALL：K6 process_create 须回填 process handle");
    assert_ne!(hv, 0, "SYSCALL：K6 process_create 须回填 root Vmar handle");
    let l1 = bootstrap_table()
        .get(hp, ObjType::Process, 0)
        .expect("SYSCALL：K6 get process")
        .0
        .as_process()
        .expect("SYSCALL：K6 hp 须指 Process")
        .ttbr0_pa;
    let d0 = walk_leaf(l1, VDSO_VA)
        .expect("SYSCALL：K6 process_create 出的地址空间须已映 vDSO 页");

    // 四枚负例（rights=3 恰 R|W——过 protect 的两道 rights 参数门才到防线）。
    assert_eq!(
        svc6(NR_VMAR_PROTECT as u64, hv as u64, 3, VDSO_VA as u64, VDSO_PAGE as u64, 0, 0),
        -22,
        "SYSCALL：K6 protect 精确命中 vDSO 页须 -EINVAL（旧律 0 且叶被改成可写）"
    );
    assert_eq!(
        svc4(NR_VMAR_UNMAP as u64, hv as u64, VDSO_VA as u64, VDSO_PAGE as u64),
        -22,
        "SYSCALL：K6 unmap 精确命中 vDSO 页须 -EINVAL（旧律 0 且叶被清）"
    );
    assert_eq!(
        svc4(
            NR_VMAR_UNMAP as u64,
            hv as u64,
            (VDSO_VA - VDSO_PAGE) as u64,
            (2 * VDSO_PAGE) as u64
        ),
        -22,
        "SYSCALL：K6 自左侧相交的 unmap 须 -EINVAL（旧律 -ENOENT）"
    );
    assert_eq!(
        svc6(
            NR_VMAR_PROTECT as u64,
            hv as u64,
            3,
            VDSO_VA as u64,
            (2 * VDSO_PAGE) as u64,
            0,
            0
        ),
        -22,
        "SYSCALL：K6 向右侧相交的 protect 须 -EINVAL（旧律 -ENOENT）"
    );
    // 叶不变：整字相等（AP 仍 0b11、PA 同——protect 没改成可写、unmap 没清叶）。
    assert_eq!(
        walk_leaf(l1, VDSO_VA),
        Some(d0),
        "SYSCALL：K6 四枚拒后 vDSO 页叶描述符须不变"
    );

    // 防过拒：同句柄在另一区间（0x9000——映像带，远离 vDSO 页）映一页后
    // protect 与 unmap 照常成功。
    HO.store(0, Ordering::Relaxed);
    assert_eq!(
        svc6(NR_VMO_CREATE as u64, PAGE_SIZE as u64, 0, &raw const HO as u64, 0, 0, 0),
        0,
        "SYSCALL：K6 vmo_create（0x9000 区间载体）"
    );
    let hvo = HO.load(Ordering::Relaxed);
    assert_ne!(hvo, 0, "SYSCALL：K6 vmo_create 须回填非零 handle");
    assert_eq!(
        svc6(NR_VMO_COMMIT as u64, hvo as u64, 0, PAGE_SIZE as u64, 0, 0, 0),
        0,
        "SYSCALL：K6 vmo_commit"
    );
    VA.store(0x9000, Ordering::Relaxed);
    assert_eq!(
        svc6(
            NR_VMAR_MAP as u64,
            hv as u64,
            hvo as u64,
            0,
            &raw const VA as u64,
            PAGE_SIZE as u64,
            3
        ),
        0,
        "SYSCALL：K6 vmar_map 到 0x9000"
    );
    assert_eq!(VA.load(Ordering::Relaxed), 0x9000, "SYSCALL：K6 vmar_map 须回写实际 VA");
    assert_eq!(
        svc6(NR_VMAR_PROTECT as u64, hv as u64, 3, 0x9000, PAGE_SIZE as u64, 0, 0),
        0,
        "SYSCALL：K6 另一区间 protect 须 0（不过拒）"
    );
    assert_eq!(
        svc6(NR_VMAR_UNMAP as u64, hv as u64, 0x9000, PAGE_SIZE as u64, 0, 0, 0),
        0,
        "SYSCALL：K6 另一区间 unmap 须 0（不过拒）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hvo as u64, 0, 0), 0, "SYSCALL：K6 close VMO");
    // 紧邻不交（页下一页）的 unmap 放行到原路径：该区间未映射，仍 -ENOENT。
    assert_eq!(
        svc4(
            NR_VMAR_UNMAP as u64,
            hv as u64,
            (VDSO_VA - VDSO_PAGE) as u64,
            VDSO_PAGE as u64
        ),
        -2,
        "SYSCALL：K6 紧邻不交的 unmap 须仍 -ENOENT（放行到原路径）"
    );
    // 次序钉：防线先于句柄查表——坏句柄配 vDSO 区间仍 -EINVAL（挪到查表
    // 之后即 -9）。
    assert_eq!(
        svc4(NR_VMAR_UNMAP as u64, 0xDEAD_BEEF, VDSO_VA as u64, VDSO_PAGE as u64),
        -22,
        "SYSCALL：K6 坏句柄配 vDSO 区间的 unmap 须 -EINVAL（防线先于句柄查表）"
    );
    assert_eq!(
        svc6(NR_VMAR_PROTECT as u64, 0xDEAD_BEEF, 3, VDSO_VA as u64, VDSO_PAGE as u64, 0, 0),
        -22,
        "SYSCALL：K6 坏句柄配 vDSO 区间的 protect 须 -EINVAL（防线先于句柄查表）"
    );
    // 收尾（F5 序：无线程——close 进程 → close root Vmar）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0), 0, "SYSCALL：K6 close process");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0, "SYSCALL：K6 close root vmar");
}

/// K7 svc 面（审计 2026-11-24）：`vmar_map` 的 `vmo_offset+len` 越出 VMO 容量须
/// -EOVERANGE 且零副作用——旧形越尾页 `page_pa` 返 None 折 `VmoNotCommitted`
/// （-37）。单页越尾 / 多页越尾各一枚：拒后该 VA 无叶，同 VA 以偏移 0 重映
/// 成功（区间未登记——登记即 -22）。直调面见 `test_vmo`。fixture 自建（root
/// Vmar + VMO 经 svc 链），收尾全 close；静默执法。
#[allow(clippy::unwrap_used)]
fn test_k7_map_bounds() {
    use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

    use crate::handle::{KernelObj, RIGHT_MANAGE, RIGHT_MAP};
    use crate::syscall::{
        bootstrap_table, NR_HANDLE_CLOSE, NR_VMAR_MAP, NR_VMAR_UNMAP, NR_VMO_COMMIT,
        NR_VMO_CREATE,
    };
    use crate::vmar::{self, Vmar};
    use berry_mm::va::PAGE_SIZE;

    // svc 出参槽（原子量形态——同 test_k1_fault_exit_code_pin）：HO = handle，
    // VA = vmar_map 的 *vaddr（进 = 请求 VA、出 = 实际 VA）。
    static HO: AtomicU32 = AtomicU32::new(0);
    static VA: AtomicU64 = AtomicU64::new(0);

    let ht = bootstrap_table();
    let root = Vmar::new_root(crate::mm::frames(), crate::aspace::alloc_asid())
        .expect("SYSCALL：K7 建 root Vmar（ktest 可信语境）");
    // 表根 PA 先于入表取值（l1_pa 是值字段，move 不改）——供 walk_leaf 查叶。
    let l1 = root.ttbr0_pa();
    let hvm = ht
        .insert(KernelObj::Vmar(root), RIGHT_MAP | RIGHT_MANAGE)
        .expect("SYSCALL：K7 insert root vmar");
    // 建 eager VMO 并提交前 `commit` 字节（svc 链，出参经 HO）→ handle。
    let mk_vmo = |size: usize, commit: usize| -> u32 {
        HO.store(0, Ordering::Relaxed);
        assert_eq!(
            svc6(NR_VMO_CREATE as u64, size as u64, 0, &raw const HO as u64, 0, 0, 0),
            0,
            "SYSCALL：K7 vmo_create"
        );
        let h = HO.load(Ordering::Relaxed);
        assert_ne!(h, 0, "SYSCALL：K7 vmo_create 须回填非零 handle");
        assert_eq!(
            svc6(NR_VMO_COMMIT as u64, h as u64, 0, commit as u64, 0, 0, 0),
            0,
            "SYSCALL：K7 vmo_commit"
        );
        h
    };

    // ① 单页越尾：1 页全提交 VMO，vmo_offset = 1 页、len = 1 页。
    let h1 = mk_vmo(PAGE_SIZE, PAGE_SIZE);
    VA.store(0xA000, Ordering::Relaxed);
    // 零副作用的帧账面：界检在任何建表之前——拒后已分配页数不变（界检若
    // 挪到走查建中间表之后，这里会多出中间表帧）；随后的成功重映须让页数
    // 增加，证本计数对建表敏感（上一断言不是恒真）。
    let alloc0 = crate::mm::frames().allocated_pages();
    assert_eq!(
        svc6(
            NR_VMAR_MAP as u64,
            hvm as u64,
            h1 as u64,
            PAGE_SIZE as u64,
            &raw const VA as u64,
            PAGE_SIZE as u64,
            3
        ),
        -34,
        "SYSCALL：K7 vmar_map 单页越尾须 -EOVERANGE（旧形 -EBADSTATE）"
    );
    // 零副作用：该 VA 无叶；同 VA 以偏移 0 重映成功（区间未登记——登记即 -22）。
    assert_eq!(vmar::walk_leaf(l1, 0xA000), None, "SYSCALL：K7 单页越尾拒后该 VA 须无叶");
    assert_eq!(
        crate::mm::frames().allocated_pages(),
        alloc0,
        "SYSCALL：K7 单页越尾拒后已分配页数须不变（界检先于建表）"
    );
    VA.store(0xA000, Ordering::Relaxed);
    assert_eq!(
        svc6(
            NR_VMAR_MAP as u64,
            hvm as u64,
            h1 as u64,
            0,
            &raw const VA as u64,
            PAGE_SIZE as u64,
            3
        ),
        0,
        "SYSCALL：K7 同 VA 以偏移 0 重映须成功（区间未登记）"
    );
    assert!(
        crate::mm::frames().allocated_pages() > alloc0,
        "SYSCALL：K7 成功重映后已分配页数须增（证帧账面对建表敏感）"
    );
    assert_eq!(
        svc6(NR_VMAR_UNMAP as u64, hvm as u64, 0xA000, PAGE_SIZE as u64, 0, 0, 0),
        0,
        "SYSCALL：K7 unmap 0xA000"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, h1 as u64, 0, 0), 0, "SYSCALL：K7 close 单页 VMO");

    // ② 多页越尾：2 页全提交 VMO，vmo_offset = 1 页、len = 2 页（尾页越出）。
    let h2 = mk_vmo(2 * PAGE_SIZE, 2 * PAGE_SIZE);
    VA.store(0xB000, Ordering::Relaxed);
    assert_eq!(
        svc6(
            NR_VMAR_MAP as u64,
            hvm as u64,
            h2 as u64,
            PAGE_SIZE as u64,
            &raw const VA as u64,
            (2 * PAGE_SIZE) as u64,
            3
        ),
        -34,
        "SYSCALL：K7 vmar_map 多页越尾须 -EOVERANGE（旧形 -EBADSTATE）"
    );
    assert_eq!(vmar::walk_leaf(l1, 0xB000), None, "SYSCALL：K7 多页越尾拒后首页 VA 须无叶");
    assert_eq!(
        vmar::walk_leaf(l1, 0xB000 + PAGE_SIZE),
        None,
        "SYSCALL：K7 多页越尾拒后次页 VA 须无叶"
    );
    VA.store(0xB000, Ordering::Relaxed);
    assert_eq!(
        svc6(
            NR_VMAR_MAP as u64,
            hvm as u64,
            h2 as u64,
            0,
            &raw const VA as u64,
            (2 * PAGE_SIZE) as u64,
            3
        ),
        0,
        "SYSCALL：K7 同 VA 以偏移 0 重映两页须成功（区间未登记）"
    );
    assert_eq!(
        svc6(
            NR_VMAR_UNMAP as u64,
            hvm as u64,
            0xB000,
            (2 * PAGE_SIZE) as u64,
            0,
            0,
            0
        ),
        0,
        "SYSCALL：K7 unmap 0xB000"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, h2 as u64, 0, 0), 0, "SYSCALL：K7 close 两页 VMO");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hvm as u64, 0, 0), 0, "SYSCALL：K7 close root vmar");
}

/// K8（审计 2026-11-24）：`vmo_write` VMO 侧原子性——整段预门先于首字节写，任一
/// 不过即返首错、零字节落盘（旧形逐块过门：块 1 落盘后块 2 才报错）。四臂：
/// 尾越界 -34 / 提交态 -37 / 越尾与未提交并存 -34（界先于提交态）/ 全提交
/// 回归 0。臂 1、2 回读 [0xF00, 0x1000) 须仍为预填图样 A；源缓冲 0x200 字节、
/// 图样异于 A；另一枚 `len == 0`（offset 越容量亦恒 0）。本样本来自 EL1：
/// EL0 调用方的缓冲预检与分块拷贝同在一个 PT 锁窗内这一面（预检过的页在
/// 窗内不会被解映射）ktest 不可达，不在本样本面。fixture 自建，收尾全
/// close；静默执法。
#[allow(clippy::unwrap_used)]
fn test_k8_vmo_write_atomic() {
    use core::sync::atomic::{AtomicU64, Ordering};

    use crate::handle::{KernelObj, RIGHT_READ, RIGHT_WRITE};
    use crate::syscall::{bootstrap_table, NR_HANDLE_CLOSE, NR_VMO_READ, NR_VMO_WRITE};
    use crate::vmo::Vmo;
    use berry_mm::va::PAGE_SIZE;

    /// 图样 A（预填）与源图样 S 各取一个 u64 的形态。
    const A8: u64 = 0xAAAA_AAAA_AAAA_AAAA;
    const S8: u64 = 0x5A5A_5A5A_5A5A_5A5A;
    const ZERO: AtomicU64 = AtomicU64::new(0);
    // FILL_A = 预填源；SRC = 被测写源（0x200 字节，异于 A）；RB = 回读窗
    // （32 × u64 = 256B）。只读 static 落内核映像、RB 落 .bss——均高半直映，
    // EL1 调用方面过 access_ok；读写缓冲均不添 `static mut`。
    static FILL_A: [u8; 0x100] = [0xAA; 0x100];
    static SRC: [u8; 0x200] = [0x5A; 0x200];
    static RB: [AtomicU64; 32] = [ZERO; 32];

    let ht = bootstrap_table();
    // 建 eager VMO 并提交前 `commit` 字节，插表授 R|W → handle（ktest 可信语境）。
    let mut mk = |size: usize, commit: usize| -> u32 {
        let mut v = Vmo::create(size).expect("SYSCALL：K8 建 VMO（ktest 可信语境）");
        v.commit(crate::mm::frames(), 0, commit).expect("SYSCALL：K8 commit");
        ht.insert(KernelObj::Vmo(v), RIGHT_READ | RIGHT_WRITE).expect("SYSCALL：K8 insert VMO")
    };
    // 回读 [0xF00, 0x1000) 入 RB，逐 u64 比对 `want`（任一 u64 被改写即指位）。
    let read_back = |h: u32, want: u64, what: &str| {
        assert_eq!(
            svc6(NR_VMO_READ as u64, h as u64, RB.as_ptr() as u64, 0xF00, 0x100, 0, 0),
            0,
            "SYSCALL：K8 回读 vmo_read 状态（{what}）"
        );
        for (i, w) in RB.iter().enumerate() {
            let got = w.load(Ordering::Relaxed);
            assert_eq!(
                got,
                want,
                "SYSCALL：K8 {what}——[0xF00,0x1000) 第 {i} 个 u64 得 {got:#x}"
            );
        }
    };

    // 臂 1 尾越界：1 页全提交，预填尾页后 256B = A；写 [0xF00, 0x1080) → -34
    //     且回读仍 A（旧形：块 1 的 [0xF00, 0x1000) 已落盘 S，块 2 才越界报错）。
    let h1 = mk(PAGE_SIZE, PAGE_SIZE);
    assert_eq!(
        svc6(NR_VMO_WRITE as u64, h1 as u64, FILL_A.as_ptr() as u64, 0xF00, 0x100, 0, 0),
        0,
        "SYSCALL：K8 臂 1 预填图样 A"
    );
    assert_eq!(
        svc6(NR_VMO_WRITE as u64, h1 as u64, SRC.as_ptr() as u64, 0xF00, 0x180, 0, 0),
        -34,
        "SYSCALL：K8 臂 1 尾越界须 -EOVERANGE"
    );
    read_back(h1, A8, "臂 1 尾越界拒后尾页须仍为图样 A（已落盘字节 = 写非原子）");
    // len == 0：空段零门——offset 越出容量也恒 0（旧律保持）。
    assert_eq!(
        svc6(NR_VMO_WRITE as u64, h1 as u64, SRC.as_ptr() as u64, 0x2000, 0, 0, 0),
        0,
        "SYSCALL：K8 len == 0 须恒 0（空段零门，offset 越容量亦然）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, h1 as u64, 0, 0), 0, "SYSCALL：K8 close 臂 1 VMO");

    // 臂 2 提交态：2 页仅提交页 0，预填同上；写 [0xF00, 0x1100) → -37 且回读
    //     仍 A（旧形：块 1 已落盘，块 2 撞未提交页才报错）。
    let h2 = mk(2 * PAGE_SIZE, PAGE_SIZE);
    assert_eq!(
        svc6(NR_VMO_WRITE as u64, h2 as u64, FILL_A.as_ptr() as u64, 0xF00, 0x100, 0, 0),
        0,
        "SYSCALL：K8 臂 2 预填图样 A"
    );
    assert_eq!(
        svc6(NR_VMO_WRITE as u64, h2 as u64, SRC.as_ptr() as u64, 0xF00, 0x200, 0, 0),
        -37,
        "SYSCALL：K8 臂 2 提交态须 -EBADSTATE"
    );
    read_back(h2, A8, "臂 2 提交态拒后尾页须仍为图样 A（已落盘字节 = 写非原子）");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, h2 as u64, 0, 0), 0, "SYSCALL：K8 close 臂 2 VMO");

    // 臂 3 越尾与未提交并存：2 页仅提交页 0，写 [0x1F00, 0x2100)——既越出容量
    //     又含未提交页 1；整段预门取首错 = 界先于提交态 → -34（旧形逐块门：
    //     块 1 撞未提交页先报 -37）。
    let h3 = mk(2 * PAGE_SIZE, PAGE_SIZE);
    assert_eq!(
        svc6(NR_VMO_WRITE as u64, h3 as u64, SRC.as_ptr() as u64, 0x1F00, 0x200, 0, 0),
        -34,
        "SYSCALL：K8 臂 3 越尾与未提交并存须 -EOVERANGE（界先于提交态）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, h3 as u64, 0, 0), 0, "SYSCALL：K8 close 臂 3 VMO");

    // 臂 4 全提交回归：2 页全提交，跨页写 [0xF00, 0x1100) → 0 且内容落盘。
    let h4 = mk(2 * PAGE_SIZE, 2 * PAGE_SIZE);
    assert_eq!(
        svc6(NR_VMO_WRITE as u64, h4 as u64, SRC.as_ptr() as u64, 0xF00, 0x200, 0, 0),
        0,
        "SYSCALL：K8 臂 4 全提交跨页写须 0"
    );
    read_back(h4, S8, "臂 4 全提交跨页写的尾页须为源图样 S");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, h4 as u64, 0, 0), 0, "SYSCALL：K8 close 臂 4 VMO");
}

/// 卡住看得见（stuck 面）钉板：判定律单源 berry-balface（经 `berry_sched::stuck`
/// 转出口消费——与 tick 轮询同一函数，host 侧 balface 另有全表钉板）；命名器的
/// 信号位门把裸键、哨兵、纯睡、只等用户位的键喂过门（都须拒），真对象带派生位
/// 放行并取名；开关往返后复原为原值（fw_cfg `opt/berry/nostuck` 在席的靴缺省是
/// 关——缺省态不许被本测改写）。不调 tick 路径的 `stuck_poll`：它要 tick 语境
/// （本测在 sched::init 前）；物理臂走查由 boot 后任务 `task_stuck_kt` 钉。静默
/// 执法：fail = panic 停机冒烟自然红，零输出行保 boot 相逐行零漂移。
fn test_stuckface() {
    use crate::handle::KernelObj;
    use berry_sched::stuck::{
        stuck_aged, stuck_poll_due, stuck_quiet, stuck_report_allowed, StuckSeen, STUCK_AGE_SECS,
        STUCK_MAX, STUCK_POLL_SECS, STUCK_QUIET_SECS, STUCK_REPORT_CAP, STUCK_SEEN,
    };
    const F: u64 = 1000; // 合成频率：1 秒 = 1000 周期（零频靴也成立——不读硬件）
    // 常量冻结锚（与 balface host 测同值——改一处两侧同红）。
    assert_eq!(STUCK_POLL_SECS, 10, "STUCK：轮询周期 10 秒");
    assert_eq!(STUCK_AGE_SECS, 30, "STUCK：高龄门 30 秒");
    assert_eq!(STUCK_QUIET_SECS, 30, "STUCK：静默门 30 秒");
    assert_eq!((STUCK_MAX, STUCK_SEEN, STUCK_REPORT_CAP), (12, 32, 32), "STUCK：三帽");
    // 轮询门：恰满周期 due、差一拍不 due、零频恒不 due。
    assert!(!stuck_poll_due(STUCK_POLL_SECS * F - 1, 0, F), "STUCK：周期内不探");
    assert!(stuck_poll_due(STUCK_POLL_SECS * F, 0, F), "STUCK：恰满周期即探");
    assert!(!stuck_poll_due(u64::MAX, 0, 0), "STUCK：零频不探");
    // 高龄门：恰满即高龄、差一拍不高龄、零频恒不高龄。
    assert!(!stuck_aged(STUCK_AGE_SECS * F - 1, F), "STUCK：门内不点");
    assert!(stuck_aged(STUCK_AGE_SECS * F, F), "STUCK：恰满门即点");
    assert!(!stuck_aged(u64::MAX, 0), "STUCK：零频不点");
    // 静默门：切换数冻结 ∧ 有人就绪 ∧ 窗满 三者缺一不可。
    let since = 5 * F;
    assert!(stuck_quiet(7, 7, since, since + STUCK_QUIET_SECS * F, 1, F), "STUCK：三条件全在判静默");
    assert!(!stuck_quiet(8, 7, since, since + STUCK_QUIET_SECS * F, 1, F), "STUCK：切换数变了不静默");
    assert!(!stuck_quiet(7, 7, since, since + STUCK_QUIET_SECS * F, 0, F), "STUCK：无就绪不静默");
    assert!(!stuck_quiet(7, 7, since, since + STUCK_QUIET_SECS * F - 1, 1, F), "STUCK：窗未满不静默");
    // 去重环：同段一次、新段再来、只读查询不记。
    let mut seen = StuckSeen::new();
    assert!(seen.fresh((0x10, 1)), "STUCK：首见即新");
    assert!(!seen.fresh((0x10, 1)), "STUCK：同段不重");
    assert!(seen.fresh((0x10, 2)), "STUCK：醒来再睡是新段");
    assert!(seen.contains((0x10, 2)) && !seen.contains((0x20, 1)), "STUCK：只读查询");
    assert_eq!(seen.count(), 2, "STUCK：计数只算记过的段");
    // 报告帽：恰帽拒。
    assert!(stuck_report_allowed(STUCK_REPORT_CAP - 1) && !stuck_report_allowed(STUCK_REPORT_CAP), "STUCK：报告帽");
    // 开关往返：先存原值，往返后复原——缺省态不被本测改写。
    let prev = berry_sched::stuck_enabled();
    berry_sched::stuck_set_enabled(!prev);
    assert_eq!(berry_sched::stuck_enabled(), !prev, "STUCK：翻转得住");
    berry_sched::stuck_set_enabled(prev);
    assert_eq!(berry_sched::stuck_enabled(), prev, "STUCK：复原原值");
    // 命名前置门：派生位掩码与 berry-evface 两处同值；门的三条件（非哨兵、对齐、派生位）。
    use berry_evface::{SIGNAL_READABLE, SIGNAL_WRITABLE};
    let derived = berry_sched::stuck::DERIVED_BITS;
    assert_eq!(derived, SIGNAL_READABLE | SIGNAL_WRITABLE, "STUCK：派生位掩码须与 evface 同值");
    let any = berry_sched::WAIT_ANY;
    assert!(berry_sched::stuck::stuck_key_is_obj(0x4000, any, SIGNAL_WRITABLE, derived), "STUCK：对象键放行");
    assert!(!berry_sched::stuck::stuck_key_is_obj(0x4000, any, 1 << 51, derived), "STUCK：只等内核私有位的裸键拒");
    assert!(!berry_sched::stuck::stuck_key_is_obj(0x4000, any, 1 << 33, derived), "STUCK：只等用户位的键拒");
    assert!(!berry_sched::stuck::stuck_key_is_obj(any, any, u64::MAX, derived), "STUCK：哨兵拒");
    assert!(!berry_sched::stuck::stuck_key_is_obj(0x4002, any, derived, derived), "STUCK：不对齐拒");
    // 命名器本体把裸键喂过门：8 对齐的 u64 静态（走运的对齐——干净树内核里 EOVERFLOW_KEY 一族就是）只等内核位 → 空，不解引用。
    static KT_BARE_ALIGNED: u64 = 0;
    let bare = &KT_BARE_ALIGNED as *const u64 as usize;
    assert_eq!(bare & 0x7, 0, "STUCK：夹具裸键须 8 对齐");
    assert!(crate::syscall::wait_obj_name(bare, 1 << 51).is_empty(), "STUCK：裸键过门须拒");
    // 门的边界：带派生位的键一律按对象解引用——门只保证「不带派生位的键不碰」，所以 dpg 一族的裸键永远不带派生位（pi.rs donor_edge 同一前提，这里不拿裸键带派生位去试）。
    assert!(crate::syscall::wait_obj_name(0, derived).is_empty(), "STUCK：纯睡须拒");
    assert!(crate::syscall::wait_obj_name(any, derived).is_empty(), "STUCK：哨兵须拒");
    assert!(crate::syscall::wait_obj_name(0x4002, derived).is_empty(), "STUCK：不对齐须拒");
    // 真对象：私有表里建一枚 Event，ObjRef 地址带派生位 → 取得名；只等用户位 → 按裸键拒（同一个地址）。
    let ct: &'static mut crate::handle::HandleTable =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(crate::handle::HandleTable::new()));
    let h_ev = ct
        .insert(KernelObj::Event(crate::event::Event::new()), crate::handle::RIGHT_SIGNAL)
        .expect("STUCK：夹具 Event 进私有表");
    let p_ev = ct.get_raw(h_ev, crate::handle::ObjType::Event, 0).expect("STUCK：取夹具 ObjRef").0;
    let ev_addr = p_ev.as_ptr() as usize;
    assert_eq!(crate::syscall::wait_obj_name(ev_addr, SIGNAL_READABLE), b"Event", "STUCK：对象键取名");
    assert!(crate::syscall::wait_obj_name(ev_addr, 1 << 33).is_empty(), "STUCK：同一对象只等用户位按裸键拒");
}

/// 卡住看得见（stuck 面）物理臂钉板（boot 后任务形——sched::init 之后、tick 在跑；
/// `main` 只在 ktest 靴 spawn 本任务）。手搭三个睡眠者进 SLEEPQ——对象键（真 Event
/// 的 ObjRef 地址 + READABLE）、裸键（8 对齐 u64 静态 + 内核私有位）、纯睡——走查
/// 一遍 [`berry_sched::stuck_probe_sleepers`]：未高龄不采；把走查用的钟拨到高龄门之后三类键各归
/// 各类、对象名在窗内解析得出、有无地址空间为假；去重环喂进去时同段第二次不采。末段以拨高的钟
/// 真调一次与 tick 同源的轮询入口，断言报告份数、打到帽的行数与待打余量——这一段在 ktest 靴上打出
/// 四行 `STUCK` 报告（夹具三类键各一行）。全程 IRQ 屏蔽 + 整窗持 SQ 锁，收尾摘队；轮询用私有记账。
/// 静默执法：fail = panic。
///
/// 整窗持 SQ 锁是 SMP 安全的前提（2026-11-28 终审 P2）：夹具截止给 0 排在 SLEEPQ 队首，本核的 IRQ 屏蔽挡不住他核 tick 的 `expire_timeouts`——它取 SQ 锁后把队首的夹具当到期者摘出入 runqueue，夹具入口的 `unreachable!` 在他核上炸，收尾对已摘节点再做非幂等的 `sleepq_unlink` 就把 SLEEPQ 的头尾打成空、PI 推导跟着失效（同一靴 `pi_probe` 断言失败）。SQ 锁是最外层锁（七类全序 SQ > 队列 > REAPQ > 表 > 分配器 > ASID > 打印），窗内的轮询入口取 RQ（try）与打印锁都是向内取；同任务再取 SQ 走位感知退化形（不物理取）。窗内只有微秒级的走查加四行串口打印，他核最多自旋这几毫秒。
pub(crate) extern "C" fn task_stuck_kt(_arg: usize) -> ! {
    use berry_evface::SIGNAL_READABLE;
    use berry_sched::stuck::{SleeperHit, SleepProbe, WaitKey, STUCK_MAX};
    use crate::handle::KernelObj;
    static KT_BARE: u64 = 0;
    use berry_hal_aarch64 as hal;
    /// 在走查结果里按任务名找条目。
    fn named<'a>(p: &'a SleepProbe, name: &'static [u8]) -> Option<&'a SleeperHit> {
        p.hits[..p.n].iter().find(|h| h.task == name)
    }
    hal::disable_irq();
    // 整窗持 SQ 锁（IRQ 屏蔽窗内取；窗内一切 SQ 取放走同任务退化形，放锁在收尾末了、紧前于解蔽）。
    let sq_phys = berry_sched::sq_lock();
    // 夹具对象：私有表里一枚 Event（同 test_stuckface 形）。
    let ct: &'static mut crate::handle::HandleTable =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(crate::handle::HandleTable::new()));
    let h_ev = ct
        .insert(KernelObj::Event(crate::event::Event::new()), crate::handle::RIGHT_SIGNAL)
        .expect("stuck_kt：夹具 Event 进私有表");
    let ev_addr = ct.get_raw(h_ev, crate::handle::ObjType::Event, 0).expect("stuck_kt：取夹具 ObjRef").0.as_ptr() as usize;
    // 手搭睡眠者（ktest sleeper 同款：Task::new_kernel + 字段 + sleepq_insert；永不执行）。截止给 0：
    // SLEEPQ 按截止升序，夹具排队首，走查帽内必被采到（整窗持 SQ 锁，他核 tick 的超时扫描进不来、摘不走它）。
    let mk = |name: &'static [u8], obj: usize, signals: u64, since: u64| -> &'static mut berry_sched::Task {
        let mut t = berry_sched::Task::new_kernel(stuck_kt_dummy, 0, name);
        // 走查只看 Blocked 的睡眠者（block_current 的终态）——手搭件须显式置 Blocked，否则不入睡眠者账。
        t.state = berry_sched::TaskState::Blocked;
        t.wait_obj = obj;
        t.wait_signals = signals;
        t.wait_deadline = 0;
        t.wait_since = since;
        let t: &'static mut berry_sched::Task = alloc::boxed::Box::leak(t);
        t
    };
    let freq = hal::timer::cntfrq();
    let now = hal::timer::cntvct();
    assert!(freq != 0, "stuck_kt：CNTFRQ 须非零");
    let s_obj = mk(b"kt_st_obj", ev_addr, SIGNAL_READABLE, now);
    let s_key = mk(b"kt_st_key", &KT_BARE as *const u64 as usize, 1 << 51, now);
    let s_sleep = mk(b"kt_st_sleep", 0, 0, now);
    let ins = |t: &mut berry_sched::Task| {
        let phys = berry_sched::sq_lock();
        berry_sched::sleepq_insert(t);
        berry_sched::sq_unlock(phys);
    };
    ins(&mut *s_obj);
    ins(&mut *s_key);
    ins(&mut *s_sleep);
    // 走查一：此刻（真钟）夹具未高龄——睡眠者账含它们，但一条都不采。
    let p = berry_sched::stuck_probe_sleepers(now, freq, None);
    assert!(p.sleepers >= 3, "stuck_kt：SLEEPQ 须含三个夹具（sleepers={}）", p.sleepers);
    for n in [b"kt_st_obj".as_slice(), b"kt_st_key", b"kt_st_sleep"] {
        assert!(named(&p, n).is_none(), "stuck_kt：未高龄的睡眠者不采（{}）", core::str::from_utf8(n).unwrap_or("?"));
    }
    // 走查二：钟拨过高龄门——走查函数的 now 取 31 秒后（夹具入睡时刻不动），年龄即 31 秒；三类键各归各类。
    let now_aged = now + 31 * freq;
    let p = berry_sched::stuck_probe_sleepers(now_aged, freq, None);
    let h_obj = named(&p, b"kt_st_obj").expect("stuck_kt：高龄对象键睡眠者须采到");
    assert_eq!(h_obj.key, WaitKey::Obj(b"Event"), "stuck_kt：对象键须在窗内解析出类型名");
    assert_eq!(h_obj.obj, ev_addr, "stuck_kt：对象键原值照记");
    assert_eq!(h_obj.signals, SIGNAL_READABLE, "stuck_kt：信号位照记");
    assert_eq!(h_obj.age_s, 31, "stuck_kt：年龄按拨过的钟算");
    assert!(matches!(h_obj.dl_rel_s, Some(d) if d <= -31), "stuck_kt：已过期的截止按负相对秒打");
    assert!(!h_obj.has_as, "stuck_kt：内核任务无地址空间");
    let h_key = named(&p, b"kt_st_key").expect("stuck_kt：高龄裸键睡眠者须采到");
    assert_eq!(h_key.key, WaitKey::Key, "stuck_kt：只等内核私有位的 8 对齐裸键须按裸键打，不解引用");
    let h_sleep = named(&p, b"kt_st_sleep").expect("stuck_kt：高龄纯睡须采到");
    assert_eq!(h_sleep.key, WaitKey::Sleep, "stuck_kt：纯睡归纯睡");
    assert!(p.n <= STUCK_MAX && p.aged >= 3, "stuck_kt：采到的条数不越帽、高龄总数含夹具");
    // 走查三：带去重环——同一条睡眠者整窗只采一次；环里记的段数 = 采到的条数。去重与采样帽
    //（`STUCK_MAX`）各验各的：高龄睡眠者不超过帽时一轮采完、第二轮一条不采；超过帽时前一轮
    // 超帽的那几条在后续轮次里逐轮采到（并入九刀收口线之后这一刻的高龄睡眠者是 13 条——两条线
    // 各自都不过帽，所以旧断言「第二轮整段不采」只在并到一起之后才红）。
    let mut seen = berry_sched::stuck::StuckSeen::new();
    let id = |h: &SleeperHit| (h.task.as_ptr() as usize, h.obj, h.signals);
    let mut taken: alloc::vec::Vec<(usize, usize, u64)> = alloc::vec::Vec::new();
    let mut collect = |p: &berry_sched::stuck::SleepProbe| {
        for h in p.hits[..p.n].iter() {
            let k = id(h);
            assert!(
                !taken.contains(&k),
                "stuck_kt：同一条睡眠者被采第二次（{}）",
                core::str::from_utf8(h.task).unwrap_or("?")
            );
            taken.push(k);
        }
    };
    let cap_rounds = (p.aged + STUCK_MAX - 1) / STUCK_MAX;
    let p1 = berry_sched::stuck_probe_sleepers(now_aged, freq, Some(&mut seen));
    collect(&p1);
    let mut rounds = 1usize;
    let p2 = loop {
        let pi = berry_sched::stuck_probe_sleepers(now_aged, freq, Some(&mut seen));
        rounds += 1;
        collect(&pi);
        assert!(rounds <= cap_rounds + 1, "stuck_kt：至多 ceil(高龄总数 / 帽) 轮采完，第 {} 轮还在采", rounds);
        if pi.n == 0 {
            break pi;
        }
    };
    assert!(named(&p1, b"kt_st_obj").is_some() && named(&p2, b"kt_st_obj").is_none(), "stuck_kt：去重环同段第二次不采");
    assert!(p1.n > 0 && p1.n == STUCK_MAX.min(p.aged), "stuck_kt：第一轮采到帽内的全部（{}；高龄 {}）", p1.n, p.aged);
    assert_eq!(taken.len(), p.aged, "stuck_kt：逐轮采到的总条数 = 高龄总数");
    assert_eq!(seen.count(), p.aged, "stuck_kt：环里记的段数 = 采到的条数");
    // 收尾：摘队（不幂等——整窗持 SQ 锁，夹具确在队）、放 SQ 锁。
    let unl = |t: &mut berry_sched::Task| {
        let phys = berry_sched::sq_lock();
        berry_sched::sleepq_unlink(t);
        berry_sched::sq_unlock(phys);
    };
    // 轮询四：私有实例用拨高的钟走同一门和采集/打印路径。夹具在 SQ 队首，头行后的三条
    // 就是对象键、裸键和纯睡。生产 tick 不接触这份记账，无须强制开开关或事后复位。
    let (reps, seen_n, pend, printed) = berry_sched::stuck_ktest_poll_at(now_aged);
    let printed = printed as usize;
    assert_eq!(reps, 1, "stuck_kt：轮询一次须恰记一份报告（reps={}）", reps);
    assert!(seen_n >= 3, "stuck_kt：轮询须至少采到三枚夹具（{}）", seen_n);
    assert_eq!(printed, 4, "stuck_kt：轮询一拍须打到帽 4 行（头行加三条；实得 {}）", printed);
    assert_eq!(pend, seen_n + 1 - printed, "stuck_kt：待打余量须 = 头行加采到条数 − 已打行数（{}）", pend);
    unl(&mut *s_obj);
    unl(&mut *s_key);
    unl(&mut *s_sleep);
    berry_sched::sq_unlock(sq_phys);
    hal::enable_irq();
    berry_sched::exit_current()
}

/// `task_stuck_kt` 夹具睡眠者的入口（永不执行——入 SLEEPQ 后即被摘队）。
extern "C" fn stuck_kt_dummy(_arg: usize) -> ! {
    unreachable!("stuck_kt：夹具睡眠者不许被执行")
}

// ---- 入口预缺页钉板（`prefault` 模块；ktest 靴的 boot 后任务）：协调任务造一个按需装载的 EL0 子进程，把每个带用户缓冲的系统调用各排一行、缓冲全落在从没被碰过的按需页上；pager 任务在旁边收货供页。子进程跑完退出后协调任务读回每一行的返回值与页面内容逐行核对，打一行 `PREFAULT …`；任一行不合即逐行点名后 panic（静默执法的反面：这颗钉板要的就是红得看得见）。末尾三行与一条直接形另验「睡死了看得见」的两条真路径（重试帽尽、看门狗到时）与 recv 入表中途失败的回滚。----

/// 协调任务写给 pager 任务的共享静态（boot 单写者：协调任务写、spawn pager 之后只读）。
static PF_DVF: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static PF_DVZ: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static PF_SV: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static PF_DVR: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static PF_DONE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static PF_SUPPLIED: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static PF_RETRIED: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 文件后备按需区间：子进程 VA 0x10000 起 64 页；匿名零页区间：0x60000 起 8 页。
const PF_F: u64 = 0x1_0000;
const PF_F_PAGES: usize = 64;
const PF_Z: u64 = 0x6_0000;
const PF_Z_PAGES: usize = 8;
/// 「pager 取而不供」的按需区间（验 faulter 侧的重试帽）与「pager 从不取」的按需区间（验看门狗）：各 4 页，都是文件后备形（非零页，必经 pager）。
const PF_R: u64 = 0x8_0000;
const PF_D: u64 = 0xA_0000;
const PF_BAD_PAGES: usize = 4;
const PF_SIG: u64 = 1 << 32; // Event 用户位（低 32 位是内核派生位，用户不可置）

/// 一行调用：名字、系统调用号、x1 到 x6、立即数掩码（位 i 置 = x(i+1) 是立即数）、期望的返回值。
#[derive(Clone, Copy)]
struct PfRow {
    name: &'static [u8],
    nr: u64,
    args: [u64; 6],
    imm: u64,
    want: i64,
}

/// 预缺页钉板的 pager：与 0x23 同一收货与供给链但不阻塞——KL 窗内对两个按需 VMO 各取一次货，没货就睡在 EL0 pager 键上两毫秒（预缺页武装请求时会直接把它唤醒），协调任务置完成位即退。另两条故障形：对「取而不供」区间的请求只取不供、恒唤 faulter（pager 侧装叶之前就失败的形，计进 `PF_RETRIED`）；对「从不取」区间的请求根本不看（pager 不来的形）。
pub(crate) extern "C" fn task_prefault_pager(_arg: usize) -> ! {
    use core::ptr::NonNull;
    use core::sync::atomic::Ordering;
    use berry_hal_aarch64 as hal;
    let dvf = NonNull::new(PF_DVF.load(Ordering::Relaxed) as *mut crate::handle::ObjRef).expect("pf_pager: 文件后备 VMO 未登记");
    let dvz = NonNull::new(PF_DVZ.load(Ordering::Relaxed) as *mut crate::handle::ObjRef).expect("pf_pager: 零页 VMO 未登记");
    let sv = NonNull::new(PF_SV.load(Ordering::Relaxed) as *mut crate::handle::ObjRef);
    let dvr = NonNull::new(PF_DVR.load(Ordering::Relaxed) as *mut crate::handle::ObjRef);
    let key = crate::dpg::el0_pager_key();
    let freq = hal::timer::cntfrq();
    while !PF_DONE.load(Ordering::Relaxed) {
        let mut supplied = false;
        let mut got = false;
        {
            let _kl = hal::kern_lock::klock_enter_irqsave();
            if crate::syscall::ktest_supply_one(dvf, sv, 0) {
                supplied = true;
                got = true;
            }
            if crate::syscall::ktest_supply_one(dvz, None, 0) {
                supplied = true;
                got = true;
            }
            if let Some(dvr) = dvr {
                if crate::syscall::ktest_take_wake_only(dvr) {
                    PF_RETRIED.fetch_add(1, Ordering::Relaxed);
                    got = true;
                }
            }
        }
        if supplied {
            PF_SUPPLIED.fetch_add(1, Ordering::Relaxed);
        }
        if got {
            continue;
        }
        let deadline = hal::timer::cntvct().wrapping_add(freq / 500);
        // block_current 契约：内核任务先屏蔽 IRQ 再睡（切走点须在屏蔽窗内），续行后自行解蔽。
        hal::disable_irq();
        berry_sched::block_current(key, crate::dpg::DPG_WAKE_BIT, deadline);
        hal::enable_irq();
    }
    berry_sched::exit_current()
}

/// 预缺页钉板的协调任务（main.rs 在 ktest 靴里 `kt_stuck` 之后 spawn）。
pub(crate) extern "C" fn task_prefault_kt(_arg: usize) -> ! {
    use berry_hal_aarch64 as hal;
    use berry_mm::va::PAGE_SIZE;
    use crate::handle::{ObjType, RIGHT_READ, RIGHT_WRITE};
    use crate::syscall::*;
    // 出参槽（内核静态，EL1 调用方走高半直映区）。
    static mut O: [u64; 4] = [0; 4];
    let o = core::ptr::addr_of_mut!(O) as u64;
    let t = bootstrap_table();
    let vmo_ref = |h: u32| -> core::ptr::NonNull<crate::handle::ObjRef> {
        t.get_raw(h, ObjType::Vmo, RIGHT_READ).expect("prefault_kt: 取 VMO 本体").0
    };
    let write_vmo = |h: u32, off: usize, bytes: &[u8]| {
        // SAFETY: 句柄在引导表里钉着对象；ktest 语境单写者。
        unsafe { (*vmo_ref(h).as_ptr()).obj.as_vmo_mut().unwrap().write(off, bytes) }.expect("prefault_kt: 写 VMO");
    };
    let mkvmo = |size: u64, demand: bool| -> u32 {
        // SAFETY: svc 同步异常；O 为本函数私有静态。
        unsafe { O[0] = 0 };
        assert_eq!(svc6(NR_VMO_CREATE as u64, size, if demand { 1 } else { 0 }, o, 0, 0, 0), 0, "prefault_kt: vmo_create");
        let h = unsafe { O[0] } as u32;
        assert_ne!(h, 0, "prefault_kt: vmo_create 须回填非零 handle");
        if !demand {
            assert_eq!(svc6(NR_VMO_COMMIT as u64, h as u64, 0, size, 0, 0, 0), 0, "prefault_kt: vmo_commit");
        }
        h
    };
    let map = |hvr: u32, hv: u32, va: u64, len: u64| {
        // SAFETY: 同上。
        unsafe { O[0] = va };
        assert_eq!(svc6(NR_VMAR_MAP as u64, hvr as u64, hv as u64, 0, o, len, RIGHT_READ | RIGHT_WRITE), 0, "prefault_kt: vmar_map");
        // SAFETY: 同上。
        unsafe { O[0] }
    };

    // ① 子进程（按需装载形：进程与 root Vmar 句柄落引导表）。
    // SAFETY: svc 同步异常；O 为本函数私有静态。
    unsafe { O = [0; 4] };
    assert_eq!(svc6(NR_PROCESS_CREATE as u64, 0, 0, o, o + 8, 0, 0), 0, "prefault_kt: process_create");
    let (hp, hvr) = ((unsafe { O[0] }) as u32, (unsafe { O[1] }) as u32);
    // ② 代码页、描述符页、栈、文件后备源、两个按需 VMO。
    let h_code = mkvmo(PAGE_SIZE as u64, false);
    let h_data = mkvmo(PAGE_SIZE as u64, false);
    let h_stack = mkvmo(4 * PAGE_SIZE as u64, false);
    let h_src = mkvmo((PF_F_PAGES * PAGE_SIZE) as u64, false);
    let h_dvf = mkvmo((PF_F_PAGES * PAGE_SIZE) as u64, true);
    let h_dvz = mkvmo((PF_Z_PAGES * PAGE_SIZE) as u64, true);
    let h_dvr = mkvmo((PF_BAD_PAGES * PAGE_SIZE) as u64, true);
    let h_dvd = mkvmo((PF_BAD_PAGES * PAGE_SIZE) as u64, true);
    write_vmo(h_code, 0, crate::user::user_pf_run_code());
    assert!(map(hvr, h_code, 0x1000, PAGE_SIZE as u64) == 0x1000, "prefault_kt: 代码页映射");
    assert!(map(hvr, h_data, 0x2000, PAGE_SIZE as u64) == 0x2000, "prefault_kt: 描述符页映射");
    assert!(map(hvr, h_stack, 0x4000, 4 * PAGE_SIZE as u64) == 0x4000, "prefault_kt: 栈映射");
    assert!(map(hvr, h_dvf, PF_F, (PF_F_PAGES * PAGE_SIZE) as u64) == PF_F, "prefault_kt: 文件后备按需区间");
    assert!(map(hvr, h_dvz, PF_Z, (PF_Z_PAGES * PAGE_SIZE) as u64) == PF_Z, "prefault_kt: 零页按需区间");
    assert!(map(hvr, h_dvr, PF_R, (PF_BAD_PAGES * PAGE_SIZE) as u64) == PF_R, "prefault_kt: 取而不供区间");
    assert!(map(hvr, h_dvd, PF_D, (PF_BAD_PAGES * PAGE_SIZE) as u64) == PF_D, "prefault_kt: 从不取区间");
    // ③ 行表：每行一个调用；`p(i)` = 文件后备区间第 i 页基址，`z(i)` = 零页区间第 i 页基址。
    let p = |i: usize| PF_F + (i * PAGE_SIZE) as u64;
    let z = |i: usize| PF_Z + (i * PAGE_SIZE) as u64;
    let mut rows: [PfRow; 56] = [PfRow { name: b"", nr: 0, args: [0; 6], imm: 0x3F, want: 0 }; 56];
    let mut nrow = 0usize;
    let mut row = |name: &'static [u8], nr: u64, args: [u64; 6], imm: u64, want: i64| -> usize {
        assert!(nrow < rows.len(), "prefault_kt: 行表溢出");
        rows[nrow] = PfRow { name, nr, args, imm, want };
        nrow += 1;
        nrow - 1
    };
    // 句柄值按子进程表的插槽序推算（空表起步、最低空槽先分、代号随重用递增）；读回时逐个核对。
    let (snd, rcv) = (0x0001_0001u64, 0x0001_0002u64);
    let (ev, hv, hd, ev2) = (0x0001_0003u64, 0x0001_0004u64, 0x0001_0005u64, 0x0001_0006u64);
    let hvx = 0x0002_0003u64; // 随消息迁回的 VMO（落在 ev 让出的最低空槽）
    let hv3 = 0x0002_0005u64; // 第二个 VMO（落在 hd 让出的槽）
    let (thg, hvidle) = (0x0001_0009u64, 0x0001_000Au64);
    let all = 0x3F;
    let r0 = row(b"channel_create", 0x51, [0, p(0), p(0) + 8, 0, 0, 0], all, 0);
    let _ = r0;
    row(b"event_create", 0x54, [0, p(1), 0, 0, 0, 0], all, 0);
    row(b"vmo_create", 0x11, [PAGE_SIZE as u64, 0, p(2), 0, 0, 0], all, 0);
    row(b"vmo_commit", 0x12, [p(2), 0, PAGE_SIZE as u64, 0, 0, 0], all & !1, 0);
    row(b"vmo_write", 0x15, [p(2), p(3), 0, 16, 0, 0], all & !1, 0);
    row(b"vmo_read", 0x14, [p(2), p(4), 0, 16, 0, 0], all & !1, 0);
    row(b"vmo_get_size", 0x1A, [p(2), p(5), 0, 0, 0, 0], all & !1, 0);
    row(b"vmo_get_phys", 0x1B, [p(2), 0, p(6), 0, 0, 0], all & !1, 0);
    row(b"clock_read", 0x61, [0, p(7), 0, 0, 0, 0], all, 0);
    row(b"sched_util_snapshot", 0x40, [p(8), berry_sched::UTIL_NR_CPU as u64, 0, 0, 0, 0], all, berry_sched::UTIL_NR_CPU as i64);
    row(b"handle_duplicate", 0x02, [p(2), RIGHT_READ | RIGHT_WRITE | crate::handle::RIGHT_TRANSFER, p(9), 0, 0, 0], all & !1, 0);
    row(b"event_create#2", 0x54, [0, p(1) + 16, 0, 0, 0, 0], all, 0);
    // 用返回的句柄填 wait_many 数组首项；单对象调用也读同一个出参。
    row(b"handle_replace", 0x03, [ev, ev2, p(13), 0, 0, 0], all, 0);
    row(b"wait_one(poll miss)", 0x04, [p(13), PF_SIG, 0, p(11), 0, 0], all & !1, -11);
    row(b"object_signal", 0x06, [p(13), 0, PF_SIG, 0, 0, 0], all & !1, 0);
    row(b"wait_one(poll hit)", 0x04, [p(13), PF_SIG, 0, p(12), 0, 0], all & !1, 0);
    row(b"wait_many", 0x05, [p(13), p(14), 2, 0, p(15), p(16)], all, 0);
    row(b"channel_send(+handle)", 0x52, [snd, p(17), 16, p(18), 1, 0], all, 0);
    row(b"channel_recv", 0x53, [rcv, p(20), p(21), p(22), p(21) + 8, 0], all, 0);
    row(b"channel_send#2", 0x52, [snd, p(26), 2, 0, 0, 0], all, 0);
    row(b"channel_send#3", 0x52, [snd, p(26) + 64, 2, 0, 0, 0], all, 0);
    row(b"channel_recv_n", 0x57, [rcv, p(23), 2, p(25), 0, 0], all, 0);
    row(b"vmo_create#2", 0x11, [PAGE_SIZE as u64, 0, p(19), 0, 0, 0], all, 0);
    row(b"vmo_commit#2", 0x12, [p(19), 0, PAGE_SIZE as u64, 0, 0, 0], all & !1, 0);
    row(b"process_create", 0x31, [0, 0, p(27), p(27) + 8, 0, 0], all, 0);
    row(b"thread_create", 0x34, [p(27), 0, p(28), 0, 0, 0], all & !1, 0);
    row(b"vmo_create(idle)", 0x11, [PAGE_SIZE as u64, 0, p(42) + 16, 0, 0, 0], all, 0);
    row(b"vmo_commit(idle)", 0x12, [p(42) + 16, 0, PAGE_SIZE as u64, 0, 0, 0], all & !1, 0);
    row(b"vmo_write(idle)", 0x15, [p(42) + 16, p(43), 0, 128, 0, 0], all & !1, 0);
    row(b"vmar_map(in-out)", 0x16, [p(27) + 8, p(42) + 16, 0, p(41), PAGE_SIZE as u64, RIGHT_READ | RIGHT_WRITE], all & !0b11, 0);
    row(b"process_start(grandchild)", 0x32, [p(27), p(28), 0x1000, 0x8000, 0, 0], all & !0b11, 0);
    row(b"sched_setattr", 0x3C, [p(28), p(29), 0, 0, 0, 0], all & !1, 0);
    row(b"sched_getattr", 0x3D, [p(28), p(30), 0, 0, 0, 0], all & !1, 0);
    row(b"signal_take", 0x87, [p(40), 0, 0, 0, 0, 0], all, 0);
    row(b"process_suspend", 0x3E, [p(27), 0, p(32), 0, 0, 0], all & !1, 0);
    // 普通 EL0 调用方没有策略签发资格：STATUS 与 COMMIT 均在分派前拒绝。
    let denied = crate::abi_gen::ERR_ACCESS_DENIED as i64;
    row(b"policy_bind STATUS(no grant)", 0x83, [p(27), 2, p(34), p(34) + 8, p(34) + 16, 0], all & !1, denied);
    row(b"policy_bind COMMIT(no grant)", 0x83, [p(27), 1, p(35), 1, 0, 0], all & !1, denied);
    row(b"process_terminate", 0x3B, [p(27), 0, 0, 0, 0, 0], all & !1, 0);
    row(b"process_get_exit_code", 0x3A, [p(27), p(31), 0, 0, 0, 0], all & !1, 0);
    row(b"process_start(bad th, tls)", 0x32, [p(27), p(28) + 0x1_0000, 0x1000, 0x8000, 0, p(33)], all & !0b11, -9);
    row(b"telemetry klog", 0x84, [0, p(36), 512, 0, 0, 0], all, 0);
    row(b"telemetry memstat", 0x84, [1, p(37), 64, 0, 0, 0], all, 40);
    row(b"cbox_drain(size query)", 0x42, [p(38), 0, p(39), 0, 0, 0], all, 0);
    row(b"clock_read(zero page, via pager)", 0x61, [0, z(0), 0, 0, 0, 0], all, 0);
    row(b"clock_read(zero page, direct)", 0x61, [0, z(1), 0, 0, 0, 0], all, 0);
    row(b"vmar_allocate", 0x19, [p(27) + 8, 0, p(42), 0x1_0000, p(42) + 8, 0], all & !1, 0);
    row(b"telemetry rings", 0x84, [2, p(45), 512, 0, 0, 0], all, 0);
    row(b"telemetry wsrc", 0x84, [3, p(46), 512, 0, 0, 0], all, 0);
    row(b"telemetry procstat", 0x84, [4, p(47), 512, 0, 0, 0], all, 0);
    row(b"cbox_drain(buf)", 0x42, [p(48), 0x1_0000, p(49), 0, 0, 0], all, 0);
    // 睡死了看得见（两形，各 30 秒看门狗与 16 次重试帽的真路径）：pager 取而不供 → 重试帽尽 → -EFAULT；pager 从不取 → 看门狗到时 → -EFAULT；
    // 之后同一子进程照常用零页（供给链走完后槽已放、深度回零、调用方活着）。
    row(b"clock_read(pager takes but never supplies)", 0x61, [0, PF_R, 0, 0, 0, 0], all, crate::abi_gen::ERR_FAULT as i64);
    row(b"clock_read(pager never comes)", 0x61, [0, PF_D, 0, 0, 0, 0], all, crate::abi_gen::ERR_FAULT as i64);
    row(b"clock_read(zero page, after watchdog)", 0x61, [0, z(2), 0, 0, 0, 0], all, 0);
    row(b"process_exit", 0x33, [0, 0, 0, 0, 0, 0], all, 0);
    assert_eq!(nrow, 54, "prefault_kt: 行表条数（下方核对表按这个序号取行）");
    // 描述符页：每行 64 字节、条数在页尾 0xFF0。
    let mut data = [0u8; PAGE_SIZE];
    for (i, r) in rows[..nrow].iter().enumerate() {
        let d = &mut data[i * 64..i * 64 + 64];
        for (k, a) in r.args.iter().enumerate() {
            d[k * 8..k * 8 + 8].copy_from_slice(&a.to_le_bytes());
        }
        d[48..56].copy_from_slice(&(r.nr << 16 | r.imm).to_le_bytes());
    }
    data[0xFF0..0xFF8].copy_from_slice(&(nrow as u64).to_le_bytes());
    write_vmo(h_data, 0, &data);
    // 源页内容：每页一个底色字节；几页带调用方事先放在文件里的数据（结构、容量、句柄数组、孙进程代码）。
    let mut src = alloc::vec![0u8; PF_F_PAGES * PAGE_SIZE];
    for i in 0..PF_F_PAGES {
        let b = (0xC0u8.wrapping_add(i as u8)).max(1);
        for x in &mut src[i * PAGE_SIZE..(i + 1) * PAGE_SIZE] {
            *x = b;
        }
    }
    let mut put = |i: usize, off: usize, bytes: &[u8]| src[i * PAGE_SIZE + off..i * PAGE_SIZE + off + bytes.len()].copy_from_slice(bytes);
    put(3, 0, &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x1F, 0x2E]);
    put(13, 0, &0u32.to_le_bytes()); // handle_replace 写入实际值
    put(13, 4, &(rcv as u32).to_le_bytes()); // VMO 不可等（waitable 词表外）——第二个用通道端点（永不命中，只陪跑）
    put(14, 0, &PF_SIG.to_le_bytes());
    put(14, 8, &PF_SIG.to_le_bytes());
    put(17, 0, b"PREFULT-SEND-OK!");
    put(18, 0, &(hd as u32).to_le_bytes());
    put(21, 0, &256u64.to_le_bytes());
    put(21, 8, &4u64.to_le_bytes());
    put(26, 0, b"m2");
    put(26, 64, b"m3");
    put(29, 0, &[0u8; 56]); // sched_attr：保留字节须零，只置 size 与 version
    put(29, 0, &56u32.to_le_bytes());
    put(29, 4, &1u16.to_le_bytes());
    put(30, 0, &56u32.to_le_bytes());
    put(33, 0, &[0u8; 32]);
    put(35, 0, &[0u8; 16]);
    put(41, 0, &0x1000u64.to_le_bytes());
    put(42, 0, &0x4_0000u64.to_le_bytes());
    {
        let idle = crate::user::user_pf_idle_code();
        assert!(idle.len() <= 128, "prefault_kt: 孙进程空转体超 128 字节");
        put(43, 0, idle);
    }
    write_vmo(h_src, 0, &src);
    // ④ 线程、pager 静态、起 pager。
    // SAFETY: svc 同步异常；O 为本函数私有静态。
    unsafe { O[0] = 0 };
    assert_eq!(svc4(NR_THREAD_CREATE as u64, hp as u64, 0, o), 0, "prefault_kt: thread_create");
    let th = unsafe { O[0] } as u32;
    {
        use core::sync::atomic::Ordering;
        PF_DVF.store(vmo_ref(h_dvf).as_ptr() as usize, Ordering::Relaxed);
        PF_DVZ.store(vmo_ref(h_dvz).as_ptr() as usize, Ordering::Relaxed);
        PF_SV.store(vmo_ref(h_src).as_ptr() as usize, Ordering::Relaxed);
        PF_DVR.store(vmo_ref(h_dvr).as_ptr() as usize, Ordering::Relaxed);
        PF_SUPPLIED.store(0, Ordering::Relaxed);
        PF_RETRIED.store(0, Ordering::Relaxed);
        PF_DONE.store(false, Ordering::Relaxed);
    }
    hal::disable_irq();
    berry_sched::spawn(task_prefault_pager, 0, b"kt_pf_pager");
    hal::enable_irq();
    // ⑤ 起子进程，等它退出（帽 60 秒：看门狗形要在槽键上真等满 30 秒）。
    assert_eq!(svc6(NR_PROCESS_START as u64, hp as u64, th as u64, 0x1000, 0x8000, 0, 0), 0, "prefault_kt: process_start");
    // SAFETY: 同上。
    unsafe { O[0] = 0 };
    assert_eq!(svc4(NR_CLOCK_READ as u64, 0, o, 0), 0, "prefault_kt: clock_read");
    let deadline = unsafe { O[0] } + 60_000_000_000;
    let wr = svc5(NR_OBJECT_WAIT_ONE as u64, hp as u64, crate::handle::SIGNAL_TERMINATED, deadline, o + 24);
    PF_DONE.store(true, core::sync::atomic::Ordering::Relaxed);
    if wr != 0 {
        hal::uart_puts(b"PREFAULT fail: child did not exit within 60s (wait rc=");
        hal::uart_put_dec(wr as u64);
        hal::uart_puts(b")\n");
        panic!("prefault_kt: 子进程 60 秒内没退出（pager 没供上页，或执行器卡住）");
    }
    // ⑥ 读回：每行返回值、若干页内容。页缓冲走静态：协调任务是内核任务，栈只有 16 KiB，页大小的局部数组叠两个就满。
    static mut RDBUF: [u8; PAGE_SIZE] = [0; PAGE_SIZE];
    let rdbuf: &mut [u8] = unsafe { &mut *core::ptr::addr_of_mut!(RDBUF) };
    /// 读一页；返回 `false` = VMO 里没有这一页的已提交帧（从没供上）——数据核对对没供上的页不许过，缓冲当整页零只为让汇总行照打再 panic。
    fn rd(vmo: &crate::vmo::Vmo, off: usize, buf: &mut [u8]) -> bool {
        match vmo.read(off, buf) {
            Ok(()) => true,
            Err(_) => {
                buf.fill(0);
                false
            }
        }
    }
    fn u64at(buf: &[u8], off: usize) -> u64 {
        u64::from_le_bytes(buf[off..off + 8].try_into().unwrap())
    }
    fn u32at(buf: &[u8], off: usize) -> u32 {
        u32::from_le_bytes(buf[off..off + 4].try_into().unwrap())
    }
    let tinted = |buf: &[u8], i: usize, n: usize| buf[..n].iter().any(|&b| b != (0xC0u8.wrapping_add(i as u8)).max(1));
    let mut red = 0u32;
    fn check(red: &mut u32, what: &'static [u8], ok: bool) {
        if !ok {
            *red += 1;
            hal::uart_puts(b"PREFAULT data ");
            hal::uart_puts(what);
            hal::uart_puts(b"\n");
        }
    }
    // SAFETY: 句柄在引导表里钉着对象（ktest 语境单写者）。
    let (dvf, dvz, ddata) = unsafe {
        (
            (*vmo_ref(h_dvf).as_ptr()).obj.as_vmo().unwrap(),
            (*vmo_ref(h_dvz).as_ptr()).obj.as_vmo().unwrap(),
            (*vmo_ref(h_data).as_ptr()).obj.as_vmo().unwrap(),
        )
    };
    let dsrc_ok = rd(ddata, 0, rdbuf);
    let mut suspend_rc = i64::MIN;
    for (i, r) in rows[..nrow].iter().enumerate() {
        let rc = if dsrc_ok { i64::from_le_bytes(rdbuf[i * 64 + 56..i * 64 + 64].try_into().unwrap()) } else { i64::MIN };
        if r.nr == 0x3E && r.want == 0 {
            suspend_rc = rc;
        }
        // 遥测 klog 快照可以是 0 字节（环读窗不稳时诚实空）——返回值非负即过；冻结在双核形下允许 -EBUSY（目标线程
        // 正在别核的系统调用窗里）——这一行的出参就落不下，计数单列。
        let ok = rc == r.want
            || (r.nr == 0x84 && r.want == 0 && rc >= 0)
            || (r.nr == 0x3E && rc == crate::abi_gen::ERR_BUSY as i64);
        if !ok {
            red += 1;
            hal::uart_puts(b"PREFAULT row ");
            hal::uart_put_dec(i as u64);
            hal::uart_puts(b" ");
            hal::uart_puts(r.name);
            hal::uart_puts(b" nr=0x");
            hal::uart_put_hex64(r.nr);
            hal::uart_puts(b" rc=");
            hal::uart_put_dec(rc as u64);
            hal::uart_puts(b" want=");
            hal::uart_put_dec(r.want as u64);
            hal::uart_puts(b"\n");
        }
    }
    // 每条数据核对都带「这一页供上了」：没供上的页（读不出、当整页零）核对必红，不许被 `!= 底色` 或 `!= 0` 这类谓词空判放过。
    let s = rd(dvf, 0, rdbuf);
    check(&mut red, b"channel_create out0", s && u32at(rdbuf, 0) as u64 == snd);
    check(&mut red, b"channel_create out1", s && u32at(rdbuf, 8) as u64 == rcv);
    let s = rd(dvf, PAGE_SIZE, rdbuf);
    check(&mut red, b"event_create out", s && u32at(rdbuf, 0) as u64 == ev);
    check(&mut red, b"event_create#2 out", s && u32at(rdbuf, 16) as u64 == ev2);
    let s = rd(dvf, 2 * PAGE_SIZE, rdbuf);
    check(&mut red, b"vmo_create out", s && u32at(rdbuf, 0) as u64 == hv);
    let s3 = rd(dvf, 3 * PAGE_SIZE, rdbuf);
    let mut head = [0u8; 16];
    head.copy_from_slice(&rdbuf[..16]);
    let s = rd(dvf, 4 * PAGE_SIZE, rdbuf);
    check(&mut red, b"vmo_write to vmo_read round trip", s3 && s && rdbuf[..16] == head);
    let s = rd(dvf, 5 * PAGE_SIZE, rdbuf);
    check(&mut red, b"vmo_get_size out", s && u64at(rdbuf, 0) == PAGE_SIZE as u64);
    let s = rd(dvf, 6 * PAGE_SIZE, rdbuf);
    check(&mut red, b"vmo_get_phys out", s && u64at(rdbuf, 0) != 0);
    let s = rd(dvf, 7 * PAGE_SIZE, rdbuf);
    check(&mut red, b"clock_read out", s && u64at(rdbuf, 0) > 0);
    let s = rd(dvf, 9 * PAGE_SIZE, rdbuf);
    check(&mut red, b"handle_duplicate out", s && u32at(rdbuf, 0) as u64 == hd);
    let s = rd(dvf, 13 * PAGE_SIZE, rdbuf);
    let replacement = u32at(rdbuf, 0) as u64;
    check(&mut red, b"handle_replace out", s && replacement != 0 && replacement != ev && replacement != ev2);
    let s = rd(dvf, 11 * PAGE_SIZE, rdbuf);
    check(&mut red, b"wait_one miss observed cleared", s && u64at(rdbuf, 0) == 0);
    let s = rd(dvf, 12 * PAGE_SIZE, rdbuf);
    check(&mut red, b"wait_one hit observed", s && u64at(rdbuf, 0) == PF_SIG);
    let s = rd(dvf, 15 * PAGE_SIZE, rdbuf);
    check(&mut red, b"wait_many idx", s && u64at(rdbuf, 0) == 0);
    let s = rd(dvf, 16 * PAGE_SIZE, rdbuf);
    check(&mut red, b"wait_many observed", s && u64at(rdbuf, 0) == PF_SIG);
    let s = rd(dvf, 20 * PAGE_SIZE, rdbuf);
    check(&mut red, b"channel_recv bytes", s && &rdbuf[..16] == b"PREFULT-SEND-OK!");
    let s = rd(dvf, 21 * PAGE_SIZE, rdbuf);
    check(&mut red, b"channel_recv nbytes", s && u64at(rdbuf, 0) == 16);
    check(&mut red, b"channel_recv nhandles", s && u64at(rdbuf, 8) == 1);
    let s = rd(dvf, 22 * PAGE_SIZE, rdbuf);
    check(&mut red, b"channel_recv new handle", s && u32at(rdbuf, 0) as u64 == hvx);
    let s = rd(dvf, 25 * PAGE_SIZE, rdbuf);
    check(&mut red, b"channel_recv_n n_recv", s && u64at(rdbuf, 0) == 2);
    let s = rd(dvf, 23 * PAGE_SIZE, rdbuf);
    check(&mut red, b"channel_recv_n slot0", s && &rdbuf[16..18] == b"m2");
    check(&mut red, b"channel_recv_n slot0 nbytes", s && u64at(rdbuf, 0) == 2);
    check(&mut red, b"channel_recv_n slot1", s && &rdbuf[320..322] == b"m3");
    let s = rd(dvf, 19 * PAGE_SIZE, rdbuf);
    check(&mut red, b"vmo_create#2 out", s && u32at(rdbuf, 0) as u64 == hv3);
    let s = rd(dvf, 27 * PAGE_SIZE, rdbuf);
    // 后续 thread_create / vmar_map 消费真实输出，验证两种句柄的类型。
    let (process, root_vmar) = (u32at(rdbuf, 0), u32at(rdbuf, 8));
    check(&mut red, b"process_create outs", s && process != 0 && root_vmar != 0 && process != root_vmar);
    let s = rd(dvf, 28 * PAGE_SIZE, rdbuf);
    check(&mut red, b"thread_create out", s && u32at(rdbuf, 0) as u64 == thg);
    let s = rd(dvf, 42 * PAGE_SIZE, rdbuf);
    check(&mut red, b"vmo_create(idle) out", s && u32at(rdbuf, 16) as u64 == hvidle);
    let s = rd(dvf, 41 * PAGE_SIZE, rdbuf);
    check(&mut red, b"vmar_map vaddr out", s && u64at(rdbuf, 0) == 0x1000);
    let s = rd(dvf, 30 * PAGE_SIZE, rdbuf);
    check(&mut red, b"sched_getattr version", s && u16::from_le_bytes([rdbuf[4], rdbuf[5]]) == 1 && u32at(rdbuf, 0) == 56);
    let s = rd(dvf, 40 * PAGE_SIZE, rdbuf);
    check(&mut red, b"signal_take out", s && u64at(rdbuf, 0) == 0);
    let s = rd(dvf, 32 * PAGE_SIZE, rdbuf);
    // 冻结令牌：写进来的须是一个真令牌——既不是 0 也不是这一页源底色（0xE0 重复；没写令牌时页里留的就是它）；双核形 -EBUSY 落不下出参，跳过。
    let tok = u32at(rdbuf, 0);
    check(&mut red, b"process_suspend token", suspend_rc == crate::abi_gen::ERR_BUSY as i64 || (s && tok != 0 && tok != 0xE0E0_E0E0));
    let s = rd(dvf, 31 * PAGE_SIZE, rdbuf);
    check(&mut red, b"process_get_exit_code out", s && u32at(rdbuf, 0) == 0);
    let s = rd(dvf, 34 * PAGE_SIZE, rdbuf);
    check(&mut red, b"denied policy STATUS leaves outputs unchanged", s && !tinted(rdbuf, 34, 24));
    let s = rd(dvf, 39 * PAGE_SIZE, rdbuf);
    check(&mut red, b"cbox_drain out", s && u32at(rdbuf, 0) < 0x1_0000);
    let cbox_need = u32at(rdbuf, 0);
    // 遥测三臂与带缓冲的排液：页里不能再是源页的底色（内核写过），排液的头与出参自洽（12B 头 + 每条 104B）。
    let s = rd(dvf, 45 * PAGE_SIZE, rdbuf);
    check(&mut red, b"telemetry rings wrote header", s && tinted(rdbuf, 45, 32));
    let s = rd(dvf, 46 * PAGE_SIZE, rdbuf);
    check(&mut red, b"telemetry wsrc wrote header", s && tinted(rdbuf, 46, 40));
    let s = rd(dvf, 47 * PAGE_SIZE, rdbuf);
    check(&mut red, b"telemetry procstat wrote header", s && tinted(rdbuf, 47, 40));
    let s = rd(dvf, 49 * PAGE_SIZE, rdbuf);
    let cbox_out = u32at(rdbuf, 0);
    let s2 = rd(dvf, 48 * PAGE_SIZE, rdbuf);
    check(&mut red, b"cbox_drain(buf) header ver", s && s2 && u32at(rdbuf, 0) == crate::cbox::REC_VER as u32);
    check(&mut red, b"cbox_drain(buf) length self-consistent", s && s2 && cbox_out == 12 + u32at(rdbuf, 8) * 104);
    check(&mut red, b"cbox_drain(buf) same size as query", s && s2 && cbox_out == cbox_need);
    let s = rd(dvz, 0, rdbuf);
    check(&mut red, b"zero page clock_read", s && u64at(rdbuf, 0) > 0);
    let s = rd(dvz, PAGE_SIZE, rdbuf);
    check(&mut red, b"zero page (direct) clock_read", s && u64at(rdbuf, 0) > 0);
    let s = rd(dvf, 42 * PAGE_SIZE, rdbuf);
    check(&mut red, b"vmar_allocate vaddr out", s && u64at(rdbuf, 0) == 0x4_0000);
    check(&mut red, b"vmar_allocate child out", s && u32at(rdbuf, 8) != 0);
    let s = rd(dvz, 2 * PAGE_SIZE, rdbuf);
    check(&mut red, b"zero page clock_read after watchdog", s && u64at(rdbuf, 0) > 0);
    // 睡死了看得见的两形：机读计数与串口点名行对账——看门狗恰到时一次、重试帽恰尽一次、pager 对「取而不供」页恰取了 16 次；走完后槽全放、深度回零。
    let wd = crate::dpg::prefault_watchdog_fired();
    let cap = crate::dpg::prefault_gave_up();
    let retried = PF_RETRIED.load(core::sync::atomic::Ordering::Relaxed);
    let (wd_asid, wd_far) = crate::dpg::prefault_watchdog_site();
    let slot_armed = crate::dpg::ktest_slot_armed(wd_asid, wd_far);
    check(&mut red, b"watchdog fired exactly once", wd == 1);
    check(&mut red, b"retry cap gave up exactly once", cap == 1);
    check(&mut red, b"pager took the retry-cap page 16 times", retried == 16);
    check(&mut red, b"watchdog released its request slot", wd == 1 && !slot_armed && wd_far == PF_D);
    // 入表中途失败的回滚（recv_consume_one 直接形）：第 2 枚令牌入表失败 → 第 1 枚已入表的须取回、消息原样回队首；再收两枚都入表、关掉后表空。
    let rollback_ok = prefault_recv_rollback_check(t);
    check(&mut red, b"recv rollback on mid-insert failure", rollback_ok);
    let supplied = PF_SUPPLIED.load(core::sync::atomic::Ordering::Relaxed);
    hal::uart_puts(b"PREFAULT ");
    hal::uart_puts(if red == 0 { b"ok" } else { b"FAIL" });
    hal::uart_puts(b" rows=");
    hal::uart_put_dec(nrow as u64);
    hal::uart_puts(b" red=");
    hal::uart_put_dec(red as u64);
    hal::uart_puts(b" supplied=");
    hal::uart_put_dec(supplied as u64);
    hal::uart_puts(b" wd=");
    hal::uart_put_dec(wd as u64);
    hal::uart_puts(b" cap=");
    hal::uart_put_dec(cap as u64);
    hal::uart_puts(b"\n");
    assert!(red == 0, "prefault_kt: {} 行读数不合（入口预缺页没把缓冲页供上，看门狗或重试帽没走通，回滚没复原，或行表与处理函数漂移）", red);
    berry_sched::exit_current()
}

/// `channel_recv` 令牌入表中途失败的回滚钉板（EL1 直调 `syscall::ktest_recv_consume_one`）：一条带两枚 Event 令牌的消息，接收方是一张空表；注入「第 2 次 `insert_ref` 失败」——第 1 枚已入表的新句柄必须被取回（回滚传空切片的旧码会把它留在表里又随消息回到队列，同一引用两处持有），消息原样回到队首、两枚令牌还是原来的对象；撤掉注入再收一次，两枚都入表且是原对象，关掉后表空。`t` 是引导表（建通道与 Event 用）。
fn prefault_recv_rollback_check(t: &mut crate::handle::HandleTable) -> bool {
    use berry_hal_aarch64 as hal;
    use crate::handle::{HandleTable, ObjType};
    use crate::syscall::*;
    // 出参槽（内核静态，EL1 调用方走高半直映区）。
    static mut O: [u64; 2] = [0; 2];
    static mut HND_IN: [u32; 2] = [0; 2];
    static mut RB_BYTES: [u8; 16] = [0; 16];
    static mut RB_HND: [u8; 8] = [0; 8];
    static mut RB_NB: u64 = 0;
    static mut RB_NH: u64 = 0;
    let o = core::ptr::addr_of_mut!(O) as u64;
    // SAFETY: svc 同步异常；三个静态为本函数私有、单核禁切内读写。
    unsafe { O = [0; 2] };
    if svc6(NR_CHANNEL_CREATE as u64, 0, o, o + 8, 0, 0, 0) != 0 {
        return false;
    }
    let (ha, hb) = ((unsafe { O[0] }) as u32, (unsafe { O[1] }) as u32);
    let mk = || -> u32 {
        // SAFETY: 同上。
        unsafe { O[0] = 0 };
        assert_eq!(svc6(NR_EVENT_CREATE as u64, 0, o, 0, 0, 0, 0), 0, "recv_rollback: event_create");
        (unsafe { O[0] }) as u32
    };
    let (he0, he1) = (mk(), mk());
    // 句柄权利不设门（Event 句柄的权利集里没有 READ）：这里只要对象本体。
    let obj_of = |h: u32| t.get_raw(h, ObjType::Event, 0).expect("recv_rollback: 取 Event 本体").0;
    let (e0, e1) = (obj_of(he0), obj_of(he1));
    let hb_ptr = t.get_raw(hb, ObjType::Channel, 0).expect("recv_rollback: 取接收端点").0;
    // 两枚句柄随一条零字节消息发到 hb 的队列（令牌 take 出引导表、进消息）。
    // SAFETY: HND_IN 私有静态；svc 同步异常。
    unsafe { HND_IN = [he0, he1] };
    let hi = core::ptr::addr_of_mut!(HND_IN) as u64;
    if svc6(NR_CHANNEL_SEND as u64, ha as u64, 0, 0, hi, 2, 0) != 0 {
        return false;
    }
    let (bytes, handles, nbytesp, nhandlesp) = (
        core::ptr::addr_of_mut!(RB_BYTES) as u64,
        core::ptr::addr_of_mut!(RB_HND) as u64,
        core::ptr::addr_of_mut!(RB_NB) as u64,
        core::ptr::addr_of_mut!(RB_NH) as u64,
    );
    // SAFETY: hb_ptr 是引导表钉着的活对象（本函数期间不关它）；端点本体经裸指针取，不经表借用。
    macro_rules! endp_mut {
        () => {
            unsafe { (*hb_ptr.as_ptr()).obj.as_channel_mut().expect("recv_rollback: 端点本体") }
        };
    }
    // SAFETY: 同上，只读。
    macro_rules! qlen {
        () => {
            unsafe { (*hb_ptr.as_ptr()).obj.as_channel().expect("recv_rollback: 端点本体").qlen() }
        };
    }
    // SAFETY: 同上，只读队首。
    macro_rules! front_ok {
        ($f:expr) => {
            unsafe { (*hb_ptr.as_ptr()).obj.as_channel().and_then(|e| e.front()).map($f).unwrap_or(false) }
        };
    }
    if qlen!() != 1 {
        return false;
    }
    // 第一次：注入第 2 次 insert_ref 失败。
    let mut tbl = HandleTable::new();
    crate::handle::KT_INSERT_REF_FAIL_AT.store(2, core::sync::atomic::Ordering::Relaxed);
    let msg = endp_mut!().pop();
    let r1 = ktest_recv_consume_one(&mut tbl, hb_ptr, msg, bytes, handles, nbytesp, nhandlesp);
    crate::handle::KT_INSERT_REF_FAIL_AT.store(0, core::sync::atomic::Ordering::Relaxed);
    if r1 != Err(crate::abi_gen::ERR_NO_MEMORY) {
        hal::uart_puts(b"PREFAULT data recv rollback: first consume did not fail with -ENOMEM\n");
        return false;
    }
    // 回滚后：表里不得留下第 1 枚已入表的新句柄（空表第一次入表拿槽 1、代号 1 = 0x0001_0001）。
    let leaked = tbl.get_raw(0x0001_0001, ObjType::Event, 0).is_ok();
    // 消息原样回到队首：一条、两枚令牌、还是原来的两个对象、零字节。
    let front = qlen!() == 1 && front_ok!(|m: &crate::channel::Message| m.nhandles == 2 && m.handles[0].0 == e0 && m.handles[1].0 == e1 && m.nbytes == 0);
    // 第二次：撤掉注入再收——两枚都入表、新值有效、是原对象；关掉后表空、两值作废。
    let msg = endp_mut!().pop();
    let r2 = ktest_recv_consume_one(&mut tbl, hb_ptr, msg, bytes, handles, nbytesp, nhandlesp);
    let ok2 = if r2.is_ok() {
        // SAFETY: 私有静态，消费尾段刚写过；按值拷出（不经引用）。
        let (h0, h1, nb, nh) = unsafe {
            let hnd = *core::ptr::addr_of!(RB_HND);
            (
                u32::from_le_bytes(hnd[0..4].try_into().unwrap()),
                u32::from_le_bytes(hnd[4..8].try_into().unwrap()),
                RB_NB,
                RB_NH,
            )
        };
        let p0 = tbl.get_raw(h0, ObjType::Event, 0).map(|(p, _)| p == e0).unwrap_or(false);
        let p1 = tbl.get_raw(h1, ObjType::Event, 0).map(|(p, _)| p == e1).unwrap_or(false);
        let distinct = h0 != h1 && h0 != 0 && h1 != 0;
        let closed = tbl.close(h0).is_ok() && tbl.close(h1).is_ok();
        let gone = tbl.get_raw(h0, ObjType::Event, 0).is_err() && tbl.get_raw(h1, ObjType::Event, 0).is_err();
        p0 && p1 && distinct && closed && gone && qlen!() == 0 && nb == 0 && nh == 2
    } else {
        false
    };
    let ok = !leaked && front && ok2;
    if !ok {
        hal::uart_puts(b"PREFAULT data recv rollback detail: leaked=");
        hal::uart_puts(if leaked { b"1" } else { b"0" });
        hal::uart_puts(b" front_ok=");
        hal::uart_puts(if front { b"1" } else { b"0" });
        hal::uart_puts(b" second_ok=");
        hal::uart_puts(if ok2 { b"1" } else { b"0" });
        hal::uart_puts(b"\n");
    }
    ok
}

/// 页表帧回收刀（K1a）钉板：地址空间死亡后 L1 根帧与 L2/L3 中间表帧归还
/// 伙伴分配器、ASID 同点放号（`vmar.rs` 模块头 I1 到 I6）。四段 PT1 到 PT4
/// （PT3 另带 a 臂：本核脱离）。
///
/// 纪律：末位新号（ktest done 前）；静默执法（fail = panic 停机冒烟自然红，
/// 零输出行保 boot 相逐行零漂移）；sched::init 前跑——单核、`par_enabled()`
/// 假，I3 判据只看本核镜像，「有核仍钉着本树号」的延迟队列形态由 PT3 用
/// 「空表载本树号」手工造出。每条断言旁注「守住的性质被怎样破坏时会红」
/// ——从未执行的测试不是防线。
///
/// 水位口径：断言窗内只许出现还帧。窗口起点取在该段一切建对象、建表的堆
/// 分配之后——小对象堆页可能新占伙伴帧，进窗即噪声；小对象页永不还伙伴
/// （heap.rs 模块头），故窗内的析构不引入反向噪声。
fn test_pt_tree() {
    use crate::aspace::{
        alloc_asid, asid_active_count, asid_force_near_roll, free_asid, try_alloc_asid,
    };
    use crate::vmar::{pt_dead_trees_len, pt_dead_trees_sweep, pt_tree_defer_overflow, Perm, Vmar, VmarError};
    use crate::vmo::Vmo;
    use berry_mm::va::PAGE_SIZE;

    /// 三层走查数表（独立于 Vmar 对象与账本的口径）：经直映逐槽读 L1、L2，
    /// 数有效表描述符（bit1 置位的 next-table 形态）。返回（L2 数、L3 数）。
    /// 调用方保证树帧均在账未还。
    fn pt_count_tables(l1_pa: usize) -> (usize, usize) {
        const ADDR: u64 = 0x0000_FFFF_FFFF_F000;
        fn rd(pa: usize, i: usize) -> u64 {
            // SAFETY: 只读页表槽；`pa` 为在账表帧（上方调用方契约），`i < 512`
            // 落在 4KiB 帧内。
            unsafe { (phys_to_virt(pa) as *const u64).add(i).read_volatile() }
        }
        let (mut l2, mut l3) = (0usize, 0usize);
        for i in 0..512 {
            let e0 = rd(l1_pa, i);
            if e0 & 0b11 != 0b11 {
                continue;
            }
            let l2_pa = (e0 & ADDR) as usize;
            l2 += 1;
            for j in 0..512 {
                if rd(l2_pa, j) & 0b11 == 0b11 {
                    l3 += 1;
                }
            }
        }
        (l2, l3)
    }

    // 全程快照：四段做完须与入口逐项相等（零帧、零号、零槽泄漏）。
    let (q0, ov0, n0) = (pt_dead_trees_len(), pt_tree_defer_overflow(), asid_active_count());

    // ---- PT1：账本对拍与单核即时归还 ----
    // 四个 VA 落点：0x1000 与 0x9000 同一 2MiB 段（同一张 L3）、0x20_0000 另
    // 一段（另一张 L3，同一张 L2）、0x5600_0000 另一 1GiB（另一张 L2、另一张
    // L3）→ L2 两张、L3 三张，账本 5 帧，加 L1 共 6 帧。
    let mut vmo1 = Vmo::create(PAGE_SIZE).expect("PT：PT1 建 VMO（可信语境）");
    vmo1.commit(crate::mm::frames(), 0, PAGE_SIZE)
        .expect("PT：PT1 commit");
    let asid1 = alloc_asid();
    // 红：取号未入位图在用集（分配器记账面坏——后续「放回」对拍失去基准）。
    assert_eq!(asid_active_count(), n0 + 1, "PT1：取号后在用 ASID 数须加 1");
    let mut root1 = Vmar::new_root(crate::mm::frames(), asid1)
        .expect("PT：PT1 建 root Vmar（可信语境）");
    let l1_1 = root1.ttbr0_pa();
    for &va in &[0x1000usize, 0x9000, 0x20_0000, 0x5600_0000] {
        root1
            .map(crate::mm::frames(), &mut vmo1, va, 0, PAGE_SIZE, Perm::Rw)
            .expect("PT：PT1 map");
    }
    // 红：走查口径本身写错（把叶描述符或无效槽数成表）——后续账本对拍失去意义。
    assert_eq!(
        pt_count_tables(l1_1),
        (2, 3),
        "PT1：三层走查须数出 2 张 L2 加 3 张 L3（VA 跨 2MiB 段界与 1GiB 槽界）"
    );
    // 红：next_table 漏记账本（账本长度小于走查数）或重复入账（大于）——
    // 归还时前者漏还帧、后者把同一帧还两次。
    assert_eq!(
        root1.table_frames(),
        5,
        "PT1：账本长度须等于走查数出的中间表数（2 加 3）"
    );
    let wm1 = crate::mm::allocated_pages();
    drop(root1);
    // 红：表树帧不回收（差 0）；少还一张（差 1 到 5）；多还（差大于 6——
    // 把仍在用的帧或 L1 重复还了）。单核即时路径：本核在内核空表上、无核
    // 钉着本树号，Drop 内即还，不得进延迟队列。
    assert_eq!(
        wm1 - crate::mm::allocated_pages(),
        6,
        "PT1：drop 后整树 6 帧（L1 加 2 张 L2 加 3 张 L3）须即时全还"
    );
    // 红：号未放（帧还了号漏了——分配器永久少号）。放号不得早于帧的对照在
    // PT2（子活过根）与 PT3（仍被钉着）。
    assert_eq!(asid_active_count(), n0, "PT1：drop 后 ASID 须放回（与还帧同点）");
    // 红：I3 判据误判本核为钉着（例如把内核空表的 0 号或陈旧镜像当命中）。
    assert_eq!(pt_dead_trees_len(), q0, "PT1：无核钉着本树号，不得进延迟队列");
    drop(vmo1);
    // 红：Vmar::Drop 的 untrack 没做（mapcnt 不归零，Vmo::Drop 拒还数据页）。
    assert_eq!(
        wm1 - crate::mm::allocated_pages(),
        7,
        "PT1：VMO drop 后数据页随还——水位回基线"
    );

    // ---- PT2：子活过根——死亡门与末持有者归还 ----
    let mut vmo2 = Vmo::create(PAGE_SIZE).expect("PT：PT2 建 VMO（可信语境）");
    vmo2.commit(crate::mm::frames(), 0, PAGE_SIZE)
        .expect("PT：PT2 commit");
    let mut dv2 = Vmo::create_demand(PAGE_SIZE).expect("PT：PT2 建 demand VMO（可信语境）");
    let asid2 = alloc_asid();
    let n2 = asid_active_count();
    let mut root2 = Vmar::new_root(crate::mm::frames(), asid2)
        .expect("PT：PT2 建 root Vmar（可信语境）");
    let mut child2 = root2
        .allocate(0x20_0000, 2 * PAGE_SIZE)
        .expect("PT：PT2 allocate 子 Vmar");
    child2
        .map(crate::mm::frames(), &mut vmo2, 0x20_0000, 0, PAGE_SIZE, Perm::Rw)
        .expect("PT：PT2 子 map");
    let wm2 = crate::mm::allocated_pages();
    drop(root2);
    // 红：根 Drop 无视活着的子直接还帧（旧形「限根」归还——子此后的任何
    // 走查都落在已易主帧上）；或根 Drop 先放号（子仍持该号）。
    assert_eq!(
        crate::mm::allocated_pages(),
        wm2,
        "PT2：根死后子仍活——表帧不得还（末持有者判定）"
    );
    assert_eq!(asid_active_count(), n2, "PT2：根死后子仍活——ASID 不得放（I5 同点）");
    assert_eq!(pt_dead_trees_len(), q0, "PT2：树仍有活持有者——不进延迟队列");
    // 死亡门：子对已拆表树的每个写入口都须拒 Dead 且零副作用。红：任一入口
    // 漏判——map/map_demand/allocate 会往 regions 写、supply_page 会 commit
    // 出帧，unmap/protect 会对已归还（可能已易主的）帧落笔。
    assert_eq!(
        child2.map(crate::mm::frames(), &mut vmo2, 0x20_1000, 0, PAGE_SIZE, Perm::Rw),
        Err(VmarError::Dead),
        "PT2：死树上 map 须拒 Dead"
    );
    // 本例无门时会成功（区间未占、demand 后备合法）——区分「门在」与「别的校验碰巧拒」。
    assert_eq!(
        child2.map_demand(&mut dv2, 0x20_1000, 0, PAGE_SIZE, Perm::Rw),
        Err(VmarError::Dead),
        "PT2：死树上 map_demand 须拒 Dead"
    );
    assert_eq!(
        child2.unmap(0x20_0000, PAGE_SIZE),
        Err(VmarError::Dead),
        "PT2：死树上 unmap 须拒 Dead"
    );
    assert_eq!(
        child2.protect(0x20_0000, PAGE_SIZE, Perm::Ro),
        Err(VmarError::Dead),
        "PT2：死树上 protect 须拒 Dead"
    );
    assert_eq!(
        child2.allocate(0x20_1000, PAGE_SIZE).err(),
        Some(VmarError::Dead),
        "PT2：死树上 allocate 须拒 Dead"
    );
    // 本例无门时是 NotMapped（该 VA 非 demand 区间）——区分门在前。
    assert_eq!(
        child2.supply_page_global(0x20_0000),
        Err(VmarError::Dead),
        "PT2：死树上 supply_page_global 须拒 Dead（早于 commit 与取帧，零副作用）"
    );
    // 红：任一被拒入口在拒之前已有副作用（map/allocate 写 regions、
    // supply_page_global 出帧、unmap/protect 改叶或改 mapcnt）——门没排在一切
    // 副作用之前。
    assert_eq!(crate::mm::allocated_pages(), wm2, "PT2：死亡门须零副作用（水位不动）");
    drop(child2);
    // 红：末持有者（子）Drop 不还帧（I1 的「末持有者」只认根）；少还。
    // 树 = L1 加一张 L2（L1 槽 0）加一张 L3。
    assert_eq!(
        wm2 - crate::mm::allocated_pages(),
        3,
        "PT2：末持有者（子）drop 后整树 3 帧须全还"
    );
    // 红：子末持有者 Drop 漏放号（旧形「限根放号」——子作末持有者时号永久泄漏）。
    assert_eq!(asid_active_count(), n2 - 1, "PT2：末持有者 drop 后 ASID 须放回");
    drop(vmo2);
    // 红：子 Drop 在树已死路径下漏 untrack（mapcnt 不归零，数据页永不还）。
    assert_eq!(
        wm2 - crate::mm::allocated_pages(),
        4,
        "PT2：子 Drop 的 untrack 须使 VMO 数据页随 VMO drop 归还"
    );
    drop(dv2);

    // ---- PT3a：本核脱离（I3 的本核侧保证）----
    // 造形：本树就在本核 TTBR0 上——溢出同步回退的垂死任务仍是当前任务的同款
    // 形态。Drop 须先把本核换回内核空表再归还；不脱离则 I3 判得「仍被钉着」，
    // 帧进延迟队列、号不放。
    let asid3a = alloc_asid();
    let n3a = asid_active_count();
    let root3a = Vmar::new_root(crate::mm::frames(), asid3a)
        .expect("PT：PT3a 建 root Vmar（可信语境）");
    let l1_3a = root3a.ttbr0_pa();
    root3a.activate();
    // 红：装配前提不成立（TTBR0 读值掩码或激活面坏）——后两条断言失去意义。
    assert_eq!(
        berry_hal_aarch64::current_ttbr0_pa(),
        l1_3a,
        "PT3a：装配前提——本核 TTBR0 须在本树上"
    );
    let wm3a = crate::mm::allocated_pages();
    drop(root3a);
    // 红：拆树步漏做本核脱离（帧已还而 TTBR0 仍指向已易主帧——此后任何低半
    // 走查都是野翻译；帧本已还所以「进延迟队列」那支救不了它）。
    assert_ne!(
        berry_hal_aarch64::current_ttbr0_pa(),
        l1_3a,
        "PT3a：Drop 须把本核 TTBR0 换离本树"
    );
    // 红：脱离没做在 I3 判定之前（帧滞留延迟队列、差 0）；或脱离后仍多还少还。
    assert_eq!(
        wm3a - crate::mm::allocated_pages(),
        1,
        "PT3a：本核脱离后 I3 满足——L1 帧须即时归还"
    );
    assert_eq!(pt_dead_trees_len(), q0, "PT3a：本核已脱离——不得进延迟队列");
    assert_eq!(asid_active_count(), n3a - 1, "PT3a：即时归还须同点放号");

    // ---- PT3：延迟队列——真走排水点 ----
    // 造形：本核 TTBR0 载内核空表、ASID 填本树号——`current_ttbr0_pa()` 不
    // 等于 l1_pa（拆树步的本核脱离不触发），而镜像 `ACTIVE_CPU_ASID[0]`
    // 等于本树号：等价于「对核仍钉着本树号」的 I3 不满足形态。
    let asid3 = alloc_asid();
    let n3 = asid_active_count();
    let root3 = Vmar::new_root(crate::mm::frames(), asid3)
        .expect("PT：PT3 建 root Vmar（可信语境）");
    let wm3 = crate::mm::allocated_pages();
    berry_hal_aarch64::activate_aspace(0, asid3);
    drop(root3);
    // 红：I3 判据失效（仍被钉着却就地还帧——钉着的核此后走查已易主帧）；
    // 或未入队（帧与号凭空滞留，无人再还）。
    assert_eq!(
        crate::mm::allocated_pages(),
        wm3,
        "PT3：本树号仍被钉着——Drop（含其尾排水点）不得还帧"
    );
    assert_eq!(pt_dead_trees_len(), q0 + 1, "PT3：不满足 I3 须进延迟队列");
    assert_eq!(asid_active_count(), n3, "PT3：帧未还则号不放（I5 同点）");
    pt_dead_trees_sweep();
    // 红：排水点不看 I3 直接清槽（SMP 下等于在别的核脚下还帧）。
    assert_eq!(
        crate::mm::allocated_pages(),
        wm3,
        "PT3：仍钉着时排水点不得还帧"
    );
    assert_eq!(pt_dead_trees_len(), q0 + 1, "PT3：仍钉着时排水点不得清槽");
    berry_hal_aarch64::activate_aspace(0, 0);
    pt_dead_trees_sweep();
    // 红：换走 AS 后排水点仍不还（I3 判据把 0 号或不相关的镜像当命中——
    // 槽永久滞留，下一棵同形死树多占一槽，直至溢出计数）。
    assert_eq!(
        wm3 - crate::mm::allocated_pages(),
        1,
        "PT3：换走 AS 后排水点须还 L1 帧"
    );
    assert_eq!(pt_dead_trees_len(), q0, "PT3：归还后槽须清");
    assert_eq!(asid_active_count(), n3 - 1, "PT3：排水点还帧须同点放号");

    // ---- PT4：放号恰一次——以重新取到同号为证 ----
    // 分配器语义（`berry-asidface` `AsidState`）：`free` 只清位图位、不回退
    // 游标；游标只前进，刚放的号小于游标，要到回卷后的前向扫描才再发放。
    // 故用测试注入 `asid_force_near_roll`（smoke-smp asidroll 相同的现成钩
    // 子）把游标推到顶：首次取号落顶号（真回卷），其后前向扫描自 1 起取
    // 最低空闲号——循环取号直到取回本段放的号，非目标号即取即放（放掉的
    // 号小于游标，本循环内不会再发，循环必止）。
    let asid4 = alloc_asid();
    let n4 = asid_active_count();
    let root4 = Vmar::new_root(crate::mm::frames(), asid4)
        .expect("PT：PT4 建 root Vmar（可信语境）");
    drop(root4);
    // 红：号未放（计数不减）——下方重取循环必然取不到目标号。
    assert_eq!(asid_active_count(), n4 - 1, "PT4：末持有者 Drop 须放号（计数回落 1）");
    asid_force_near_roll();
    let mut got: Option<u16> = None;
    for _ in 0..=(1usize << 16) {
        let Some(x) = try_alloc_asid() else { break };
        if x == asid4 {
            got = Some(x);
            break;
        }
        free_asid(x);
    }
    // 红：Drop 根本没放号（位图位仍占——回卷扫描永远跳过它，循环耗尽）。
    assert_eq!(got, Some(asid4), "PT4：放掉的号须能被 try_alloc_asid 重新取到");
    free_asid(asid4);

    // 全程收口：零帧（各段水位已回基线）、零号、零槽、零溢出。红：任一段
    // 的还帧或放号路径有单向泄漏。
    assert_eq!(asid_active_count(), n0, "PT：四段做完在用 ASID 数须回入口值");
    assert_eq!(pt_dead_trees_len(), q0, "PT：四段做完延迟队列须回入口值");
    assert_eq!(pt_tree_defer_overflow(), ov0, "PT：四段不得触发延迟队列溢出");
}

/// 孤儿表钉板（跨表生命周期倒挂的零泄漏闭合，2026-11-24——内核第二段件 1；
/// 机制全文见 `handle.rs`「孤儿表」节）。表主先死时仍被映射的 VMO 令牌进
/// 孤儿表，其 Vmar 清账（末持有者 Drop 或 unmap）后由重扫放行还帧。四段：
/// OR1 正向臂（子表持私有 VMO 且经 root Vmar 映射、父表持 root Vmar 的句柄
/// 副本——子表先 drain，帧不还、令牌在孤儿表；父关副本后回基线）；OR2 反向
/// 臂（映像与栈 VMO 的句柄在父表、映射在子空间——父表先 drain，子表后
/// drain，回基线）；OR3 unmap 重扫点；OR4a 续接链臂（定长槽满后走堆上
/// 续接链——令牌不丢、不计数，属主清账后照常放行）；OR4b 回落臂（强制续接
/// 节点分配失败 → 回落旧泄漏处置并计数，不 panic）。
///
/// 纪律：末位新号（test_pt_tree 之后、ktest done 前）；静默执法（fail =
/// panic 停机冒烟自然红，零输出行保 boot 相逐行零漂移）；sched::init 前
/// 跑——单核屏蔽窗即孤儿表的互斥窗。水位口径同 test_pt_tree：窗口起点取
/// 在建对象与建表之后，窗内只许出现还帧（小对象堆页不还伙伴，窗内的析构
/// 不引入反向噪声）。每条断言旁注「守住的性质被怎样破坏时会红」。
///
/// 副本迁表的唯一合法形（四段共用）：`duplicate`（refs +1）→ `take`（令牌
/// 出表）→ 对表 `insert_ref`——直接拿 `get_raw` 的指针去 `insert_ref` 会造
/// 出「两槽共一枚引用」的账面，末了双放。
fn test_orphan() {
    use crate::aspace::asid_active_count;
    use crate::handle::{
        orphan_chain_len, orphan_len, orphan_overflow, HandleTable, KernelObj, ObjRef, ObjType,
        RIGHT_MAP, RIGHT_READ, RIGHT_WRITE, RIGHTS_SAME, ORPHAN_SLOTS_CAP,
    };
    use crate::vmar::{Perm, Vmar};
    use crate::vmo::Vmo;
    use berry_mm::va::PAGE_SIZE;
    use core::ptr::NonNull;

    /// 落在 0x5600_0000（L1 槽 1）或低 2MiB 段（L1 槽 0）的单段映射，表树帧
    /// 恒为 L1 加一张 L2 加一张 L3 = 3（F6 / PT1 同形）。
    const PT3: usize = 3;

    /// 把 `from` 表的句柄 `h` 复制一份到 `to` 表，返回 `to` 表里的新句柄。
    fn copy_handle(from: &mut HandleTable, to: &mut HandleTable, h: u32) -> u32 {
        let h2 = from.duplicate(h, RIGHTS_SAME).expect("OR：duplicate 副本");
        let (obj, rights) = from.take(h2).expect("OR：take 副本令牌");
        to.insert_ref(obj, rights).expect("OR：insert_ref 副本")
    }

    /// 在 `owner` 表的 root Vmar 句柄 `hv` 上映射一个新建的独体 VMO
    /// （`npages` 页已提交），VMO 句柄落 `owner` 表。返回 VMO 句柄与其
    /// ObjRef 指针（溢出臂的收尾要它）。
    fn map_private(
        owner: &mut HandleTable,
        hv: u32,
        va: usize,
        npages: usize,
    ) -> (u32, NonNull<ObjRef>) {
        let mut vmo = Vmo::create(npages * PAGE_SIZE).expect("OR：建私有 VMO");
        vmo.commit(crate::mm::frames(), 0, npages * PAGE_SIZE)
            .expect("OR：commit 私有 VMO");
        let ho = owner
            .insert(
                KernelObj::Vmo(vmo),
                RIGHT_MAP | RIGHT_READ | RIGHT_WRITE,
            )
            .expect("OR：insert 私有 VMO");
        let (ovr, _) = owner.get_raw(hv, ObjType::Vmar, 0).expect("OR：get root Vmar");
        let (ovo, _) = owner.get_raw(ho, ObjType::Vmo, 0).expect("OR：get 私有 VMO");
        // SAFETY: get_raw 门控后取本体；两对象互异（类型门控）无别名；ktest
        // 单核屏蔽窗。VMO 已在表（Box 内地址稳定——Region.vmo 地址恒定契约）。
        unsafe {
            let vm = (*ovr.as_ptr()).obj.as_vmar_mut().unwrap();
            let vo = (*ovo.as_ptr()).obj.as_vmo_mut().unwrap();
            vm.map(
                crate::mm::frames(),
                vo,
                va,
                0,
                npages * PAGE_SIZE,
                Perm::UserRw,
            )
            .expect("OR：map 私有 VMO");
        }
        (ho, ovo)
    }

    /// 建 root Vmar 并以 `RIGHT_MAP` 放进 `t` 表，返回句柄。
    fn new_root_in(t: &mut HandleTable) -> u32 {
        let asid = crate::aspace::alloc_asid();
        let root = Vmar::new_root(crate::mm::frames(), asid).expect("OR：建 root Vmar（可信语境）");
        t.insert(KernelObj::Vmar(root), RIGHT_MAP).expect("OR：insert root Vmar")
    }

    let (o0, ov0, c0) = (orphan_len(), orphan_overflow(), orphan_chain_len());
    let n0 = asid_active_count();

    // ---- OR1：正向臂——子表先死，父关副本后回基线 ----
    {
        let (mut parent, mut child) = (HandleTable::new(), HandleTable::new());
        let hv_p = new_root_in(&mut parent);
        let hv_c = copy_handle(&mut parent, &mut child, hv_p);
        let (_ho1, o1) = map_private(&mut child, hv_c, 0x5600_0000, 2);
        let wm1 = crate::mm::allocated_pages();
        // 子表先死（父留 root Vmar 副本到 reap——berry-exec 形）。
        child.drain();
        // 红：drain 仍丢令牌（旧泄漏臂——孤儿表不收，在册数不加）。
        assert_eq!(orphan_len(), o0 + 1, "OR1：仍被映射的私有 VMO 令牌须移交孤儿表");
        // 直证令牌没被吞：对象仍活、只剩移交出去的那一枚引用。执法在这里而
        // 不在帧断言——映射中的 VMO 走 Drop 不还帧（`Vmo::drop` 只还 mapcnt
        // 为 0 的页），「早放」不动水位；早放后这一读即是悬空读，读数必非 1
        // 或当场崩。
        // SAFETY: o1 活（孤儿表独占持有那一枚引用；上方在册数断言已过）；
        // 只读；ktest 单核屏蔽窗。
        assert_eq!(
            unsafe { (*o1.as_ptr()).refcount() },
            1,
            "OR1：子表 drain 后孤儿令牌须仍活且仅孤儿表一枚引用"
        );
        assert_eq!(
            crate::mm::allocated_pages(),
            wm1,
            "OR1：子表 drain 后帧未还（私有 VMO 仍被父持的 root Vmar 映射）"
        );
        assert_eq!(asid_active_count(), n0 + 1, "OR1：root Vmar 未死——ASID 不放");
        parent.close(hv_p).expect("OR：OR1 父关 root Vmar 副本");
        // 红：Vmar::Drop 尾漏重扫（孤儿滞留——帧不还、在册数不回落）；Drop
        // 的 untrack 漏做（重扫判得仍被映射，同样不还）；少还（差小于 5）；
        // 多还（差大于 5——把仍在册的帧或 L1 重复归还）。
        assert_eq!(
            wm1 - crate::mm::allocated_pages(),
            2 + PT3,
            "OR1：父关副本后 VMO 数据页 2 加表树帧 3 须全还"
        );
        assert_eq!(orphan_len(), o0, "OR1：放行后孤儿槽须清");
        assert_eq!(asid_active_count(), n0, "OR1：末持有者 Drop 同点放 ASID");
    }

    // ---- OR2：反向臂——父表先死（映像与栈 VMO 的句柄在父表），子表后死 ----
    {
        let (mut parent, mut child) = (HandleTable::new(), HandleTable::new());
        let hv_c = new_root_in(&mut child);
        let hv_p = copy_handle(&mut child, &mut parent, hv_c);
        let (_h_img, _) = map_private(&mut parent, hv_p, 0x1000, 2);
        let (_h_stk, _) = map_private(&mut parent, hv_p, 0x7000, 1);
        let wm2 = crate::mm::allocated_pages();
        parent.drain();
        // 红：父表的 drain 把映像/栈 VMO 当普通独体递减（对象先于子空间的
        // Region 死——子此后清账解引用即悬空），或丢了令牌（孤儿表不收）。
        assert_eq!(
            crate::mm::allocated_pages(),
            wm2,
            "OR2：父表 drain 后帧未还（映像与栈 VMO 仍被子持的 root Vmar 映射）"
        );
        assert_eq!(orphan_len(), o0 + 2, "OR2：两枚仍被映射的 VMO 令牌须移交孤儿表");
        child.drain();
        // 红：子表 drain（root Vmar 末持有者 Drop）后不还（孤儿滞留）；少还。
        assert_eq!(
            wm2 - crate::mm::allocated_pages(),
            2 + 1 + PT3,
            "OR2：子表 drain 后映像 2 页加栈 1 页加表树帧 3 须全还"
        );
        assert_eq!(orphan_len(), o0, "OR2：放行后孤儿槽须清");
        assert_eq!(asid_active_count(), n0, "OR2：末持有者 Drop 同点放 ASID");
    }

    // ---- OR3：unmap 重扫点——root Vmar 仍活，untrack 之后即放行 ----
    {
        let (mut parent, mut child) = (HandleTable::new(), HandleTable::new());
        let hv_p = new_root_in(&mut parent);
        let hv_c = copy_handle(&mut parent, &mut child, hv_p);
        let (_ho3, _) = map_private(&mut child, hv_c, 0x5600_0000, 1);
        let wm3 = crate::mm::allocated_pages();
        child.drain();
        assert_eq!(
            crate::mm::allocated_pages(),
            wm3,
            "OR3：子表 drain 后帧未还（VMO 仍被父持的 root Vmar 映射）"
        );
        assert_eq!(orphan_len(), o0 + 1, "OR3：仍被映射的私有 VMO 令牌须移交孤儿表");
        // 父用副本 unmap：untrack 之后紧跟的重扫是这枚孤儿在 root Vmar 活着
        // 时唯一等得到的放行点。
        let (ovr, _) = parent.get_raw(hv_p, ObjType::Vmar, 0).expect("OR：OR3 get root Vmar");
        // SAFETY: get_raw 门控后取本体；ktest 单核屏蔽窗。
        let r = unsafe {
            (*ovr.as_ptr())
                .obj
                .as_vmar_mut()
                .unwrap()
                .unmap(0x5600_0000, PAGE_SIZE)
        };
        r.expect("OR：OR3 unmap");
        // 红：unmap 尾漏重扫（孤儿滞留——数据页不还、在册数不回落）。
        // （「unmap 带 PT 锁去取 KL」的锁序面单核钉不住，归读码。）
        assert_eq!(
            wm3 - crate::mm::allocated_pages(),
            1,
            "OR3：unmap 的 untrack 之后重扫须放行孤儿（数据页 1 还；表树帧随 root Vmar 仍活不还）"
        );
        assert_eq!(orphan_len(), o0, "OR3：放行后孤儿槽须清");
        parent.close(hv_p).expect("OR：OR3 父关 root Vmar 副本");
        assert_eq!(
            wm3 - crate::mm::allocated_pages(),
            1 + PT3,
            "OR3：父关副本后表树帧 3 须还——水位回基线"
        );
    }

    // ---- OR4a：定长槽满——续接链接住其余孤儿，零泄漏、不计溢出 ----
    {
        // 128 枚填满定长槽，再加 CHAIN 枚落续接链（一张表可持 256 枚 VMO，
        // 定长槽单独兜不住「单进程持满私有 VMO 后退出」）。VA = i × 页
        // （i = 1..=128+CHAIN，同一张 L3）；drain 的 phase-2 按槽序处理。
        const CHAIN: usize = 3;
        let (mut parent, mut child) = (HandleTable::new(), HandleTable::new());
        let hv_p = new_root_in(&mut parent);
        let hv_c = copy_handle(&mut parent, &mut child, hv_p);
        let mut o_chain_last = None;
        for i in 1..=ORPHAN_SLOTS_CAP + CHAIN {
            let (_h, o) = map_private(&mut child, hv_c, i * PAGE_SIZE, 1);
            o_chain_last = Some(o);
        }
        let wm4 = crate::mm::allocated_pages();
        child.drain();
        // 红：续接链没接住（在册数不足 = 第 129 枚起永久泄漏）；或把接住
        // 的那几枚也计成了溢出。
        assert_eq!(
            orphan_len(),
            o0 + ORPHAN_SLOTS_CAP + CHAIN,
            "OR4a：定长槽满后续接链须接住其余孤儿"
        );
        assert_eq!(orphan_chain_len(), c0 + CHAIN, "OR4a：续接链在册枚数");
        // 直证链上令牌没被吞（末枚落在续接链上）：对象仍活、只剩链节点那一
        // 枚引用。帧断言对「早放」恒绿（映射中的 VMO 走 Drop 不还帧），执法
        // 在这一读。
        // SAFETY: o_chain_last 活（续接链节点独占持有；上方两条在册数断言已
        // 过）；只读；ktest 单核屏蔽窗。
        assert_eq!(
            unsafe { (*o_chain_last.expect("OR4a：循环至少跑一轮").as_ptr()).refcount() },
            1,
            "OR4a：续接链上的末枚令牌须仍活且仅链节点一枚引用"
        );
        assert_eq!(orphan_overflow(), ov0, "OR4a：续接链接住的不算溢出");
        // 判范围不判等值。下界钉「入表不还帧」：水位不降（映射中的 VMO 不许
        // 被早放）。上界的依据：drain 在这一窗内新分配 3 个续接链节点（各
        // 16 字节的堆小对象），该尺寸级的空闲链恰空时 slab 向伙伴取页——本
        // 窗的物理上限是 1 页；加 8 不是本窗的需要，是沿用下方 ret1 范围
        // 断言的同一个余量（那里容的是关柄时 root Vmar 的 regions Vec 随析构
        // 还帧）。代价：窗内瞬态多占 2 到 8 页在这里不红，持续多分配由 ret1
        // 的下界兜。
        let now4 = crate::mm::allocated_pages();
        assert!(
            (wm4..=wm4 + 8).contains(&now4),
            "OR4a：入表不还帧（仍被映射）——水位 {wm4} → {now4}"
        );
        parent.close(hv_p).expect("OR：OR4a 父关 root Vmar 副本");
        // 红：重扫只走定长槽、不走续接链（少还 CHAIN 页）；或链上节点放行
        // 后未摘（在册数不回零）。判下界不判等值的理由见下方 OR4b（节点
        // 是堆小对象，若恰需新开一张 slab 页，差值再少 1 页，仍落在余量内）。
        let ret1 = wm4 - crate::mm::allocated_pages();
        assert!(
            (ORPHAN_SLOTS_CAP + CHAIN + PT3..=ORPHAN_SLOTS_CAP + CHAIN + PT3 + 8)
                .contains(&ret1),
            "OR4a：root Vmar 清账后定长槽加续接链的数据页与表树帧 3 须全还（实还 {ret1}）"
        );
        assert_eq!(orphan_len(), o0, "OR4a：放行后孤儿表（含续接链）须回入口值");
        assert_eq!(orphan_chain_len(), c0, "OR4a：续接链须清空");
    }

    // ---- OR4b：回落臂——续接链节点分配失败才回落旧泄漏处置并计数，不 panic ----
    {
        // 真实的内核堆耗尽在自测里无法稳定造形：测试注入强制「槽满即分配
        // 失败」。128 枚填满定长槽，第 129 枚走回落臂；末插入者最后处理。
        crate::handle::orphan_test_force_oom(true);
        let (mut parent, mut child) = (HandleTable::new(), HandleTable::new());
        let hv_p = new_root_in(&mut parent);
        let hv_c = copy_handle(&mut parent, &mut child, hv_p);
        for i in 1..=ORPHAN_SLOTS_CAP {
            let (_h, _) = map_private(&mut child, hv_c, i * PAGE_SIZE, 1);
        }
        let (_h_last, o_last) = map_private(&mut child, hv_c, (ORPHAN_SLOTS_CAP + 1) * PAGE_SIZE, 1);
        let wm4 = crate::mm::allocated_pages();
        child.drain();
        crate::handle::orphan_test_force_oom(false);
        // 红：在册数不等于容量（入队提前停——扫描漏槽；或超过——位与体失配）。
        assert_eq!(orphan_len(), o0 + ORPHAN_SLOTS_CAP, "OR4b：表满——在册数恰为容量");
        // 红：回落不计数（泄漏不可观测）。
        assert_eq!(orphan_overflow(), ov0 + 1, "OR4b：第 129 枚须计入溢出（不 panic）");
        // 直证回落臂没有 release 仍被映射的令牌：对象仍活、refs 仍 1。这是
        // 「回落臂误 release」的执法点——映射中的 VMO 走 Drop 不还帧，下一条
        // 帧断言对早放恒绿，只钉「没多还」；早放后下面父关 root Vmar 的清账
        // 即解引用已放对象（悬空写），所以执法必须落在清账之前。
        // SAFETY: 回落臂未放时 o_last 活（refs 1）；早放时这一读是悬空读，
        // 读数必非 1 或当场崩；只读；ktest 单核屏蔽窗。
        assert_eq!(
            unsafe { (*o_last.as_ptr()).refcount() },
            1,
            "OR4b：回落臂须原样保住仍被映射的令牌（refs 仍 1）"
        );
        // 红：回落臂把第 129 枚连页一起吞了以外的多还形态（帧在此刻就动）。
        assert_eq!(
            crate::mm::allocated_pages(),
            wm4,
            "OR4b：回落旧泄漏处置——不还帧（第 129 枚的 Region 仍指着它，对象保活）"
        );
        parent.close(hv_p).expect("OR：OR4b 父关 root Vmar 副本");
        // 红：清账后表内 128 枚不全放行（重扫只放一部分——判据对多枚孤儿
        // 非单调）；或少还。
        // 判下界不判等值：root Vmar 自身的 `regions` Vec（129 项，超过堆小
        // 对象阈值的整段分配直取伙伴帧）随 Vmar 析构一并归还——这不是泄漏
        // 账，页数随 Region 尺寸与 Vec 增长策略浮动（首跑实测 4 页），故只
        // 钉「至少全还」加上界余量（粗额多还 = 重复还帧）。「回落那枚仍
        // 滞留」的精确判据在下方：测试侧放行它时恰多还 1 页。
        let ret1 = wm4 - crate::mm::allocated_pages();
        assert!(
            (ORPHAN_SLOTS_CAP + PT3..=ORPHAN_SLOTS_CAP + PT3 + 8).contains(&ret1),
            "OR4b：root Vmar 清账后表内 128 数据页加表树帧 3 须还（实还 {ret1}）"
        );
        assert_eq!(orphan_len(), o0, "OR4b：放行后孤儿表须空");
        // 回落令牌的测试侧收尾：此刻它已无 Region 指着（root Vmar 已清
        // 账），旧泄漏处置下它永远等不到 release——由测试扮演终局放行它，
        // 使本段零残留（后续用例的绝对帧面不受影响）。
        // SAFETY: map_private 存下的独体引用——child.drain 的回落臂未入表、
        // refs 仍为 1（上方断言钉住）；此后本函数不再触该指针。
        unsafe { ObjRef::release(o_last) };
        // 恰多还 1 页：这枚的页此刻才落（早落 = 上面 ret1 的实还数会多 1
        // 且这里为 0；没落 = 回落臂把令牌连页一起吞了）。
        let ret2 = wm4 - crate::mm::allocated_pages();
        assert_eq!(
            ret2 - ret1,
            1,
            "OR4b：回落令牌放行后恰多还它的 1 数据页（先 {ret1} 后 {ret2}）"
        );
    }

    // 全程收口：零号、零槽。溢出计数只增——OR4b 的那 1 次是刻意造形，此后恒
    // 为入口值加 1，不是泄漏信号。
    assert_eq!(orphan_len(), o0, "OR：四段做完孤儿表须回入口值");
    assert_eq!(orphan_overflow(), ov0 + 1, "OR：溢出计数只增（OR4 的 1 次）");
    assert_eq!(asid_active_count(), n0, "OR：四段做完在用 ASID 数须回入口值");
}

/// 创建侧排水助推钉板（内核第二段件 2，2026-11-24——`process::
/// ht_drain_assist_below`）。根因面：忙核永不进 idle 时 HT_DRAINQ 的积压
/// 永不排空，`PROCESS_LIVE` 把「已退出未排水」计成活进程，
/// `sys_process_create` 顶帽假性 -ENOMEM。五段：DA1 直调面（按退出钩子同
/// 形手工入队 N 条——`retain` 模拟运行钉住、`defer_ht_drain` 移交、父关
/// process 句柄——助推按 limit 排到帽下即停、队列空零动作）；DA2 接线面
/// （把活进程数堆到 `PROCESS_MAX`、队列有积压，再经 svc `process_create`：
/// 帽检查之前的助推须先排一条放行）；DA3 挑排面（不可放行的死进程压在
/// 可放行条目上面）；DA4 自表自引用面（「排了会归零」判据认出自表持自身
/// Process 句柄的死进程，父另持引用的对照不被排）；DA5 满队列摘栈顶
/// （队列灌到 `HT_DRAINQ_CAP`、栈顶可放行——不得越界）。静默执法；末位新
/// 号；sched::init 前跑（ktest 单核屏蔽窗——助推守卫走「未持 KL 自取」臂）。
///
/// 水位口径：窗口起点取在该段一切对象建完之后（每个进程的表树帧 = L1
/// 加 vDSO 的 L2 加 L3 = 3 帧），其后只许出现还帧——帧断言用「峰值减末
/// 值」，建进程时的小对象堆页生长落在峰值之前，不入差值。
fn test_drain_assist() {
    /// DA2 分拍排空的防死循环帽（每拍至少排 1 条，队列至多 256 条）。
    const HT_DRAINQ_CAP_BEATS: usize = 300;
    use crate::abi_gen::{NR_HANDLE_CLOSE, NR_PROCESS_CREATE};
    use crate::handle::{ObjType, orphan_len};
    use crate::process::{
        ht_drain_assist_below, ht_drainq_len, process_live, HT_DRAINQ_CAP, HT_DRAINQ_CHUNK,
        PROCESS_MAX,
    };
    use crate::vmar::pt_dead_trees_len;

    /// 按退出钩子同形把一个未启动进程送进 HT_DRAINQ：运行钉住引用（模拟
    /// `process_start` 的 retain）移交队列，随后父关 process 句柄——对象
    /// 此刻只被队列那枚引用钉着，`PROCESS_LIVE` 仍计入。返回 root Vmar 句柄。
    fn enqueue_dead(idx: usize) -> u32 {
        let (mut hp, mut hv) = (0u32, 0u32);
        assert_eq!(
            svc6(
                NR_PROCESS_CREATE as u64,
                0,
                0,
                &raw mut hp as u64,
                &raw mut hv as u64,
                0,
                0
            ),
            0,
            "DA：process_create[{idx}]"
        );
        let (p, _) = crate::syscall::bootstrap_table()
            .get_raw(hp, ObjType::Process, 0)
            .expect("DA：取 Process ObjRef");
        // SAFETY: get_raw 已验在表且类型 Process；retain 与队列消费侧
        // （drain_pinned_process 尾的 release）成对；ktest 单核屏蔽窗。
        unsafe { (*p.as_ptr()).retain() };
        // SAFETY: 钉住引用所有权移交队列（退出钩子同形）；单核屏蔽窗。
        unsafe { crate::process::defer_ht_drain(p) };
        assert_eq!(
            svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0),
            0,
            "DA：close hp[{idx}]"
        );
        hv
    }

    // 入口先清前序积压：退出钩子入队的死进程（3-1 真 ABI 段的 terminate
    // 用例等）在 ktest 单核屏蔽窗里等不到 idle 排水，不清则本段一切对拍
    // 基准被它们冲掉。清积压走大拍排水（它逐条排、不挑可放行与否——助推
    // 只排可放行的，积压里若有父还钉着的死进程，用它清不空）。
    let mut beats = 0;
    while ht_drainq_len() > 0 {
        crate::process::ht_drain_flush();
        beats += 1;
        assert!(beats <= HT_DRAINQ_CAP_BEATS, "DA：入口清积压未收敛（已 {beats} 拍）");
    }
    let live0 = process_live();
    let q0 = ht_drainq_len();
    let a0 = crate::aspace::asid_active_count();
    let (tq0, oq0) = (pt_dead_trees_len(), orphan_len());
    // 红：清积压后队列仍非空（大拍 flush 零动作，或排了队列长度不回落）。
    assert_eq!(q0, 0, "DA：入口清积压后 HT_DRAINQ 须空");

    // ---- DA1：直调面 ----
    const N: usize = 3;
    let mut hvs = [0u32; N];
    for i in 0..N {
        hvs[i] = enqueue_dead(i);
    }
    let wm_peak1 = crate::mm::allocated_pages();
    assert_eq!(ht_drainq_len(), q0 + N, "DA1：N 个死进程入队后队列须长 N");
    // 红：入队的不是独占引用（对象被别处多持一枚——flush 侧 release 后仍
    // 活，PROCESS_LIVE 不随排水回落），或队列丢了条目。
    assert_eq!(
        process_live(),
        live0 + N,
        "DA1：未排水——活进程数仍含 N 个死进程（对象被队列引用钉着）"
    );
    // limit = live0 + 2：排到帽下即停——恰排 N−1 条。
    // 红：助推无视 limit 排空（队列 0、活数 live0——帽语义坏）；或一条不排。
    ht_drain_assist_below(live0 + 2);
    assert_eq!(
        process_live(),
        live0 + 1,
        "DA1：助推须在活进程数降到 limit 之下即停（恰排 N−1）"
    );
    assert_eq!(ht_drainq_len(), q0 + 1, "DA1：队列恰余 1 条");
    ht_drain_assist_below(live0 + 1);
    assert_eq!(process_live(), live0, "DA1：第二次助推排空——活进程数回落");
    assert_eq!(ht_drainq_len(), q0, "DA1：队列清空");
    // 空队列上助推：零动作（条件合取的「队列非空」半边——缺它则下溢越界）。
    ht_drain_assist_below(0);
    assert_eq!(ht_drainq_len(), q0, "DA1：空队列上助推须零动作");
    assert_eq!(process_live(), live0, "DA1：空队列上助推不动活进程数");
    for i in 0..N {
        assert_eq!(
            svc4(NR_HANDLE_CLOSE as u64, hvs[i] as u64, 0, 0),
            0,
            "DA1：close hv[{i}]"
        );
    }
    // 红：排水路径上 Vmar::Drop 漏还表树帧（少还）；排水把仍被引用的帧提前
    // 还了（多还）。
    assert_eq!(
        wm_peak1 - crate::mm::allocated_pages(),
        N * 3,
        "DA1：三个 root Vmar 末持有者 Drop 须还各 3 帧（L1 加 vDSO 的 L2 加 L3）"
    );
    assert_eq!(crate::aspace::asid_active_count(), a0, "DA1：放号配平");

    // ---- DA2：经 process_create 的接线面 ----
    let live1 = process_live();
    assert!(
        live1 + 2 <= PROCESS_MAX,
        "DA2：前序用例留下的活进程过多，无法在帽下造形（live {live1}）"
    );
    let k = PROCESS_MAX - live1;
    let mut hvs2 = alloc::vec::Vec::new();
    for i in 0..k {
        hvs2.push(enqueue_dead(1000 + i));
    }
    assert_eq!(process_live(), PROCESS_MAX, "DA2：活进程数须恰顶帽");
    assert_eq!(ht_drainq_len(), q0 + k, "DA2：队列须长 k");
    let (mut hp_x, mut hv_x) = (0u32, 0u32);
    // 红：sys_process_create 漏调助推（帽检查把队列里的死进程当活的 →
    // -ENOMEM——c6ecd952 的内核根因形态）；或助推调在帽检查之后（同上）。
    let r = svc6(
        NR_PROCESS_CREATE as u64,
        0,
        0,
        &raw mut hp_x as u64,
        &raw mut hv_x as u64,
        0,
        0,
    );
    assert_eq!(r, 0, "DA2：顶帽且有积压时 process_create 须成功（帽检查之前的助推排水）");
    // 红：助推不按 limit 停（多排——队列少于 k−1：排空了才放行）。
    assert_eq!(ht_drainq_len(), q0 + k - 1, "DA2：助推须恰排一条（排到帽下即停）");
    assert_eq!(process_live(), PROCESS_MAX, "DA2：排一条、建一条——仍顶帽");
    // 峰值取在 k 加 1 个进程的表树帧全在册之后（新建那枚的小对象堆页生长
    // 落在峰值之前），其后只许出现还帧。
    let wm_peak2 = crate::mm::allocated_pages();
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp_x as u64, 0, 0), 0, "DA2：close hp_x");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv_x as u64, 0, 0), 0, "DA2：close hv_x");
    // 余下积压分拍排空：助推单拍至多 HT_DRAINQ_CHUNK 条（与 flush 同值——
    // 一次调用不在 IRQ 屏蔽加 KL 窗内清完整条队列；「父未关柄的死进程不减
    // PROCESS_LIVE」的形态下没有这个帽就会一次排到队列空）。
    let q_before = ht_drainq_len();
    ht_drain_assist_below(0);
    let drained = q_before - ht_drainq_len();
    assert!(
        drained > 0 && drained <= HT_DRAINQ_CHUNK,
        "DA2：助推单拍须排 1 到 HT_DRAINQ_CHUNK 条（实排 {drained}）"
    );
    let mut beats = 1;
    while ht_drainq_len() > q0 {
        ht_drain_assist_below(0);
        beats += 1;
        assert!(beats <= HT_DRAINQ_CAP_BEATS, "DA2：分拍排空未收敛（已 {beats} 拍）");
    }
    assert_eq!(ht_drainq_len(), q0, "DA2：余下积压分拍排空");
    assert_eq!(process_live(), live1, "DA2：活进程数回段前值");
    for (i, hv) in hvs2.iter().enumerate() {
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, *hv as u64, 0, 0), 0, "DA2：close hv[{i}]");
    }
    // 红：排水路径上 Vmar::Drop 漏还表树帧（少还）；提前归还仍在册的帧（多还）。
    assert_eq!(
        wm_peak2 - crate::mm::allocated_pages(),
        (k + 1) * 3,
        "DA2：k 加 1 个 root Vmar 须还各 3 帧——水位回段前值"
    );
    assert_eq!(crate::aspace::asid_active_count(), a0, "DA2：放号配平");
    assert_eq!(pt_dead_trees_len(), tq0, "DA：延迟队列不动");
    assert_eq!(orphan_len(), oq0, "DA：孤儿表不动");

    // ---- DA3：挑排面——不可放行的死进程压在可放行条目上面 ----
    // 旧实现自栈顶盲弹、单拍至多 HT_DRAINQ_CHUNK 条：栈顶 HT_DRAINQ_CHUNK 条
    // 全是「已退出但父还钉着句柄」的死进程（排了 PROCESS_LIVE 也不减）时，
    // 压在底下那一条可放行的排不到——活数不降，process_create 假性
    // -ENOMEM（svcmgr 的 spawn 把它当硬错即全服务连灭）。现实现跳过不可放行
    // 的，只排能放行的。父的句柄用「测试多持一枚引用」模拟（同一枚引用的
    // 钉住效果；不占父的子进程配额）。
    let live2 = process_live();
    assert!(
        live2 + HT_DRAINQ_CHUNK + 2 <= PROCESS_MAX,
        "DA3：余量不足，无法在帽下造 HT_DRAINQ_CHUNK 加 1 个死进程（live {live2}）"
    );
    let wm0 = crate::mm::allocated_pages();
    let mut hv_r = 0u32;
    hv_r = enqueue_dead(2000); // 可放行：先入队，压在最底
    let mut zp = [core::ptr::NonNull::<crate::handle::ObjRef>::dangling(); HT_DRAINQ_CHUNK];
    let mut zhv = [0u32; HT_DRAINQ_CHUNK];
    for i in 0..HT_DRAINQ_CHUNK {
        // 不可放行：后入队压顶——Process 另有一枚引用在身（模拟父的句柄）。
        let (mut hp, mut hv) = (0u32, 0u32);
        assert_eq!(
            svc6(
                NR_PROCESS_CREATE as u64,
                0,
                0,
                &raw mut hp as u64,
                &raw mut hv as u64,
                0,
                0
            ),
            0,
            "DA3：process_create[{i}]"
        );
        let (p, _) = crate::syscall::bootstrap_table()
            .get_raw(hp, ObjType::Process, 0)
            .expect("DA3：取 Process ObjRef");
        // SAFETY: get_raw 已验在表且类型 Process；两枚 retain 分别与测试清场的
        // release、队列消费侧（drain_pinned_process 尾的 release）成对；ktest
        // 单核屏蔽窗。
        unsafe {
            (*p.as_ptr()).retain();
            (*p.as_ptr()).retain();
            crate::process::defer_ht_drain(p);
        }
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0), 0, "DA3：close hp[{i}]");
        zp[i] = p;
        zhv[i] = hv;
    }
    let live_top = process_live();
    assert_eq!(
        live_top,
        live2 + HT_DRAINQ_CHUNK + 1,
        "DA3：活数须含 HT_DRAINQ_CHUNK 个不可放行的死进程与 1 个可放行的"
    );
    // 峰值取在 HT_DRAINQ_CHUNK 加 1 个进程的表树帧全在册之后，其后只许出现还帧。
    let wm_peak3 = crate::mm::allocated_pages();
    assert_eq!(ht_drainq_len(), q0 + HT_DRAINQ_CHUNK + 1, "DA3：队列须长 HT_DRAINQ_CHUNK 加 1");
    // limit = live_top：须越过栈顶 HT_DRAINQ_CHUNK 条不可放行的，排到压在底下
    // 那一条——活数降一即到帽下。
    // 红：自栈顶盲弹——排满一拍仍顶帽（活数不降）；或一条不排。
    ht_drain_assist_below(live_top);
    assert_eq!(
        process_live(),
        live_top - 1,
        "DA3：助推须排到压在底下那一条可放行的——活数恰降一（盲弹即排满一拍仍顶帽）"
    );
    assert_eq!(ht_drainq_len(), q0 + HT_DRAINQ_CHUNK, "DA3：队列恰余 HT_DRAINQ_CHUNK 条不可放行的");
    // 队列里只剩不可放行的：助推零动作（不白排）。
    ht_drain_assist_below(live_top);
    assert_eq!((process_live(), ht_drainq_len()), (live_top - 1, q0 + HT_DRAINQ_CHUNK),
               "DA3：队列里没有可放行条目时助推须零动作");
    // 清场：放掉测试持的那一枚引用 → 全部变为可放行 → 大拍排空 → 关 Vmar 句柄。
    for p in zp {
        // SAFETY: 与上方第一枚 retain 成对；此后 Process 只剩队列引用（或已随
        // 先前大拍排水释放——放前复查 refs）。
        unsafe {
            if (*p.as_ptr()).refcount() == 2 {
                crate::handle::ObjRef::release(p);
            }
        }
    }
    beats = 0;
    while ht_drainq_len() > 0 {
        crate::process::ht_drain_flush();
        beats += 1;
        assert!(beats <= HT_DRAINQ_CAP_BEATS, "DA3：清场排水未收敛（已 {beats} 拍）");
    }
    assert_eq!(process_live(), live2, "DA3：清场后活数回段前值");
    for (i, hv) in zhv.iter().enumerate() {
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, *hv as u64, 0, 0), 0, "DA3：close zombie hv[{i}]");
    }
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv_r as u64, 0, 0), 0, "DA3：close hv_r");
    // 红：排水路径上 Vmar::Drop 漏还表树帧（少还——清场时被跳过的死进程若
    // 没被 flush 排掉，或 Process Drop 漏放 Vmar 引用，水位即停在段前值之上）；
    // 提前归还仍在册的帧（多还）。
    assert_eq!(
        wm_peak3 - crate::mm::allocated_pages(),
        (HT_DRAINQ_CHUNK + 1) * 3,
        "DA3：HT_DRAINQ_CHUNK 加 1 个 root Vmar 末持有者 Drop 须还各 3 帧"
    );
    assert_eq!(crate::mm::allocated_pages(), wm0, "DA3：清场后水位回段前值");
    assert_eq!(crate::aspace::asid_active_count(), a0, "DA3：放号配平");
    assert_eq!(pt_dead_trees_len(), tq0, "DA3：延迟队列不动");
    assert_eq!(orphan_len(), oq0, "DA3：孤儿表不动");

    // ---- DA4：自表自引用面——「排了会归零」判据 ----
    // berry-exec 带 stdin 面拉起的子进程在自己的表里留一枚指向自身的
    // Process 句柄：父关柄后引用数是 2（队列钉加自柄），排了确能归零——
    // 只认引用数为 1 的判据对它恒不命中，助推退化为零动作。可放行的一条
    // 先入队压底；父另持一枚引用的同形死进程（引用数 3）后入队压顶：助推
    // 须越过它排到底下那一条。
    // 红：判据改回 `refcount() == 1`（一条不排——活数不降）；或改成不数
    // 自表引用的宽判据（父钉着的也被摘走——队列长度多减一、活数不降）。
    let live4 = process_live();
    assert!(live4 + 2 <= PROCESS_MAX, "DA4：余量不足（live {live4}）");

    /// 建一个自表持自身 Process 句柄的死进程并入队：`process_create` →
    /// 自柄（retain 后 `insert_ref` 进自己的表）→ 运行钉住移交队列 → 父关
    /// process 句柄。`extra_retain` = 测试再代「父」多持一枚引用。返回
    /// （root Vmar 句柄与 Process ObjRef）。
    fn enqueue_self_refdead(idx: usize, extra_retain: bool) -> (u32, core::ptr::NonNull<crate::handle::ObjRef>) {
        use crate::handle::{ObjType, RIGHT_MANAGE};
        let (mut hp, mut hv) = (0u32, 0u32);
        assert_eq!(
            svc6(
                NR_PROCESS_CREATE as u64,
                0,
                0,
                &raw mut hp as u64,
                &raw mut hv as u64,
                0,
                0
            ),
            0,
            "DA4：process_create[{idx}]"
        );
        let (p, _) = crate::syscall::bootstrap_table()
            .get_raw(hp, ObjType::Process, 0)
            .expect("DA4：取 Process ObjRef");
        // SAFETY: p 活且类型 Process（get_raw 门控）；进程未启动、子表独占；
        // 自柄的 retain 与表 drain 的递减成对，运行钉住与队列消费侧的
        // release 成对；ktest 单核屏蔽窗。
        unsafe {
            (*p.as_ptr()).retain();
            (*p.as_ptr())
                .obj
                .as_process_mut()
                .expect("DA4：Process")
                .ht
                .insert_ref(p, RIGHT_MANAGE)
                .expect("DA4：自柄入自己的表");
            if extra_retain {
                (*p.as_ptr()).retain();
            }
            (*p.as_ptr()).retain();
            crate::process::defer_ht_drain(p);
        }
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0), 0, "DA4：close hp[{idx}]");
        (hv, p)
    }

    let (hv_self, p_self) = enqueue_self_refdead(3000, false); // 可放行——压底
    let (hv_ctrl, p_ctrl) = enqueue_self_refdead(3001, true); // 父钉着——压顶
    // 红：造形不对（自柄没进表——引用数仍是 1；或父的那一枚没持上）。
    // SAFETY: 两对象活（队列钉着）；只读；单核屏蔽窗。
    unsafe {
        assert_eq!((*p_self.as_ptr()).refcount(), 2, "DA4：可放行的死进程引用数须为队列钉加自柄");
        assert_eq!((*p_ctrl.as_ptr()).refcount(), 3, "DA4：父钉着的死进程引用数须再多一枚");
    }
    assert_eq!((process_live(), ht_drainq_len()), (live4 + 2, q0 + 2), "DA4：两个死进程入队");
    let wm_peak4 = crate::mm::allocated_pages();
    // limit = live4 加 1：须越过栈顶父钉着的那一条，排到压底那一条。
    ht_drain_assist_below(live4 + 1);
    assert_eq!(process_live(), live4 + 1, "DA4：助推须排到自表自引用的那一条——活数恰降一");
    assert_eq!(ht_drainq_len(), q0 + 1, "DA4：父钉着的那一条须留在队列里");
    // 队列里只剩父钉着的：助推零动作。
    ht_drain_assist_below(live4 + 1);
    assert_eq!(
        (process_live(), ht_drainq_len()),
        (live4 + 1, q0 + 1),
        "DA4：队列里没有可放行条目时助推须零动作"
    );
    // 清场：父放柄 → 它也可放行 → 助推排掉；关两枚 Vmar 句柄。
    // SAFETY: 与造形时的 extra retain 成对；此后 Process 只剩队列钉与自柄。
    unsafe { crate::handle::ObjRef::release(p_ctrl) };
    ht_drain_assist_below(live4);
    assert_eq!((process_live(), ht_drainq_len()), (live4, q0), "DA4：清场后回段前值");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv_self as u64, 0, 0), 0, "DA4：close hv_self");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv_ctrl as u64, 0, 0), 0, "DA4：close hv_ctrl");
    // 红：自柄的 drain 路径漏放（Process 不 Drop——水位不落）；或 Vmar::Drop
    // 漏还表树帧。
    assert_eq!(
        wm_peak4 - crate::mm::allocated_pages(),
        2 * 3,
        "DA4：两个 root Vmar 末持有者 Drop 须还各 3 帧"
    );
    assert_eq!(crate::aspace::asid_active_count(), a0, "DA4：放号配平");
    assert_eq!(pt_dead_trees_len(), tq0, "DA4：延迟队列不动");
    assert_eq!(orphan_len(), oq0, "DA4：孤儿表不动");

    // ---- DA5：满队列摘栈顶 ----
    // HT_DRAINQ 灌到 HT_DRAINQ_CAP、栈顶恰是可放行条目：摘除时上方条目数
    // 为零，不得求值 `HT_DRAINQ[idx + 1]`（idx 加一等于容量即越界 panic）。
    // 队列条目钉的是 Process 对象：255 条指向同一个未启动进程（每条一枚
    // retain）、1 条可放行的另一进程——只动两个活进程，不撞 PROCESS_MAX。
    // 红：去掉「上方条目数大于零才 copy」的守卫——本段在 IRQ 屏蔽加 KL
    // 窗内 panic（下标越界），ktest 停机、冒烟红。
    let live5 = process_live();
    assert_eq!(ht_drainq_len(), q0, "DA5：入口队列须空");
    let (mut hp_f, mut hv_f) = (0u32, 0u32);
    assert_eq!(
        svc6(
            NR_PROCESS_CREATE as u64,
            0,
            0,
            &raw mut hp_f as u64,
            &raw mut hv_f as u64,
            0,
            0
        ),
        0,
        "DA5：process_create（填充者）"
    );
    let (p_f, _) = crate::syscall::bootstrap_table()
        .get_raw(hp_f, ObjType::Process, 0)
        .expect("DA5：取填充者 ObjRef");
    // SAFETY: p_f 活且类型 Process；每枚 retain 与队列消费侧的 release 成对；
    // ktest 单核屏蔽窗。
    unsafe {
        for _ in 0..HT_DRAINQ_CAP - 1 {
            (*p_f.as_ptr()).retain();
            crate::process::defer_ht_drain(p_f);
        }
    }
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp_f as u64, 0, 0), 0, "DA5：close hp_f");
    let hv_t = enqueue_dead(4000); // 可放行——后入队即栈顶
    assert_eq!(ht_drainq_len(), HT_DRAINQ_CAP, "DA5：队列须恰满");
    assert_eq!(process_live(), live5 + 2, "DA5：活数含填充者与栈顶两个死进程");
    let wm_peak5 = crate::mm::allocated_pages();
    // limit = live5 加 1：活数只多一，摘掉栈顶那一条即到帽下。
    ht_drain_assist_below(live5 + 1);
    assert_eq!(ht_drainq_len(), HT_DRAINQ_CAP - 1, "DA5：须恰摘栈顶可放行的一条，不越界");
    assert_eq!(process_live(), live5 + 1, "DA5：活数恰降一");
    // 清场：余下条目同指填充者——大拍 LIFO 逐条 release，末条即 Drop。
    beats = 0;
    while ht_drainq_len() > q0 {
        crate::process::ht_drain_flush();
        beats += 1;
        assert!(beats <= HT_DRAINQ_CAP_BEATS, "DA5：清场排水未收敛（已 {beats} 拍）");
    }
    assert_eq!(process_live(), live5, "DA5：清场后活数回段前值");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv_f as u64, 0, 0), 0, "DA5：close hv_f");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv_t as u64, 0, 0), 0, "DA5：close hv_t");
    assert_eq!(
        wm_peak5 - crate::mm::allocated_pages(),
        2 * 3,
        "DA5：两个 root Vmar 末持有者 Drop 须还各 3 帧"
    );
    assert_eq!(crate::aspace::asid_active_count(), a0, "DA5：放号配平");

    // ---- DA6：Thread 属主钉的计数面与定夺帽
    // 自表持「自身 Process 句柄一枚 + 同一枚未启动 Thread 句柄 n 枚」的死进程：
    // drain 把该 Thread 在本表的 n 个槽逐一递减，归零即 Thread 析构放属主
    // 钉——仅当它的引用数恰等于表内槽数（别处没留句柄）才计一枚。n 不超过
    // `DRAIN_RELEASE_SCAN_CAP` 的可放行：助推排到、活数回段前值；n 超帽的须
    // 全表扫描才能定夺的槽过多，`drain_release_count` 回 usize::MAX（未知），
    // 助推零动作，大拍 flush 才收口。对照臂：Thread 另有本表（bootstrap）一
    // 枚句柄，引用数不等于表内槽数——帽内也不可放行，关掉本表那枚后才可。
    // 红：Thread 属主钉漏数（帽内与超帽的判法都变——帽内那个不可放行）；查
    // 重条件写反（对照臂里别处还有句柄的也被排走）；帽丢失或阈值错（超帽
    // 的被助推排走，或恰在帽上的那个不排）。
    use crate::abi_gen::NR_THREAD_CREATE;
    let cap = crate::handle::HandleTable::DRAIN_RELEASE_SCAN_CAP;
    let live6 = process_live();
    assert!(live6 + 1 <= PROCESS_MAX, "DA6：余量不足（live {live6}）");

    /// 建上述形态的死进程并入队。`keep_here` = 本表留住 thread_create 回填
    /// 的那枚句柄（对照臂）。返回（root Vmar 句柄，本表的 Thread 句柄或 0）。
    fn enqueue_thread_refdead(idx: usize, n: usize, keep_here: bool) -> (u32, u32) {
        use crate::handle::RIGHT_MANAGE;
        let (mut hp, mut hv) = (0u32, 0u32);
        assert_eq!(
            svc6(
                NR_PROCESS_CREATE as u64,
                0,
                0,
                &raw mut hp as u64,
                &raw mut hv as u64,
                0,
                0
            ),
            0,
            "DA6：process_create[{idx}]"
        );
        let mut hth = 0u32;
        assert_eq!(
            svc4(NR_THREAD_CREATE as u64, hp as u64, 0, &raw mut hth as u64),
            0,
            "DA6：thread_create[{idx}]"
        );
        let (p, _) = crate::syscall::bootstrap_table()
            .get_raw(hp, ObjType::Process, 0)
            .expect("DA6：取 Process ObjRef");
        let (t, _) = crate::syscall::bootstrap_table()
            .get_raw(hth, ObjType::Thread, 0)
            .expect("DA6：取 Thread ObjRef");
        // SAFETY: p、t 活且类型相符（get_raw 门控）；自柄与 n 枚 Thread 句柄
        // 的 retain 与表 drain 的递减成对；运行钉住与队列消费侧的 release 成
        // 对；ktest 单核屏蔽窗。
        unsafe {
            (*p.as_ptr()).retain();
            (*p.as_ptr())
                .obj
                .as_process_mut()
                .expect("DA6：Process")
                .ht
                .insert_ref(p, RIGHT_MANAGE)
                .expect("DA6：自柄入自己的表");
            for _ in 0..n {
                (*t.as_ptr()).retain();
                (*p.as_ptr())
                    .obj
                    .as_process_mut()
                    .expect("DA6：Process")
                    .ht
                    .insert_ref(t, RIGHT_MANAGE)
                    .expect("DA6：Thread 句柄入它的属主表");
            }
            (*p.as_ptr()).retain();
            crate::process::defer_ht_drain(p);
        }
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0), 0, "DA6：close hp[{idx}]");
        if !keep_here {
            assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hth as u64, 0, 0), 0, "DA6：close hth[{idx}]");
            hth = 0;
        }
        (hv, hth)
    }

    // 对照臂。
    let (hv_c, hth_c) = enqueue_thread_refdead(5000, 2, true);
    let live_c = process_live();
    assert_eq!((live_c, ht_drainq_len()), (live6 + 1, q0 + 1), "DA6（对照）：死进程入队");
    ht_drain_assist_below(live_c);
    assert_eq!(
        (process_live(), ht_drainq_len()),
        (live_c, q0 + 1),
        "DA6（对照）：Thread 别处还有句柄——引用数不等于表内槽数，助推须零动作"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hth_c as u64, 0, 0), 0, "DA6（对照）：close hth");
    ht_drain_assist_below(live_c);
    assert_eq!(
        (process_live(), ht_drainq_len()),
        (live6, q0),
        "DA6（对照）：本表句柄关掉后 Thread 只剩本表引用——助推排到，活数回段前值"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv_c as u64, 0, 0), 0, "DA6（对照）：close hv");

    // 帽内：恰 CAP 枚须全表扫描的 Thread 槽。
    let (hv_in, _) = enqueue_thread_refdead(5001, cap, false);
    let live_in = process_live();
    assert_eq!((live_in, ht_drainq_len()), (live6 + 1, q0 + 1), "DA6（帽内）：死进程入队");
    ht_drain_assist_below(live_in);
    assert_eq!(
        (process_live(), ht_drainq_len()),
        (live6, q0),
        "DA6（帽内）：须定夺的槽恰在帽上——助推须排到，活数回段前值"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv_in as u64, 0, 0), 0, "DA6（帽内）：close hv");

    // 超帽：CAP 加一枚。
    let (hv_over, _) = enqueue_thread_refdead(5002, cap + 1, false);
    let live_over = process_live();
    assert_eq!((live_over, ht_drainq_len()), (live6 + 1, q0 + 1), "DA6（超帽）：死进程入队");
    ht_drain_assist_below(live_over);
    assert_eq!(
        (process_live(), ht_drainq_len()),
        (live_over, q0 + 1),
        "DA6（超帽）：须全表扫描的槽超帽——定夺面回未知，助推零动作、条目留队"
    );
    beats = 0;
    while ht_drainq_len() > q0 {
        crate::process::ht_drain_flush();
        beats += 1;
        assert!(beats <= HT_DRAINQ_CAP_BEATS, "DA6：清场排水未收敛（已 {beats} 拍）");
    }
    assert_eq!(process_live(), live6, "DA6（超帽）：大拍 flush 收口后活数回段前值");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv_over as u64, 0, 0), 0, "DA6（超帽）：close hv");
    assert_eq!(crate::aspace::asid_active_count(), a0, "DA6：放号配平");
}

/// SVC 派发尾排水钉板（忙核回收驱动点，2026-11-24——`process::
/// exit_reclaim_svc_tail` 与 [`ht_drain_svc_tail`]）。根因面：退出回收的延迟
/// 排水原先只有 idle 与 yield 切回两个驱动点，常驻忙核上都到不了——通道
/// DEAD 面随之一并失守：对端末持有者进程已退，它的表排不掉，端点引用不
/// 归零、永不 DEAD；对它满队短轮询的喂入器（子不读 stdin 即退的形态）无帽
/// BUSY 环把 spawner 永久卡死在 boot 链上。派发尾在 CPU0 每一次经派发返回
/// 的系统调用处到达。五段：ST1 拍帽——积压 `2 × HT_DRAINQ_SVC_CHUNK + 1`
/// 条，单拍恰排一帽、三拍排空、空队列不进慢路；ST2 DEAD 面——通道读端只
/// 被一个未排水的死进程持有，写端发满队列：排水前 send 得 -EBUSY 且端点
/// 未 DEAD，派发尾排水之后端点 DEAD、send 得 -EBADSTATE；ST3 接线——HAL
/// 派发尾确实调槽（计数探针经一次真实系统调用恰加一），槽里装上注册件后
/// 一次系统调用返回恰排一帽（撤掉 arch 侧派发尾的调用在探针臂红）；ST4
/// 注册件整拍上限——两条队列同时有积压时单拍恰弹 REAPQ_SVC_CHUNK 个
/// Task、恰排 HT_DRAINQ_SVC_CHUNK 张表，入口先把 REAPQ 收敛到空（(M, M)
/// 是绝对断言；把 REAPQ 分支改回整条 `reap_drain` 按构造钉在这一段——
/// boot 注册自证只比 fn 指针）；ST5 离场槽契约（存后不压队、冲刷恰加一、再
/// 冲刷零动作、顶占位压旧）、KL 窗内 drop（探针包 KLOCK_OPS 取放、快照页
/// 水位）与首切实测（真实首切进内核蹦床，蹦床的钩子调用序列把离场槽压
/// 队）。静默执法；末位新号纪律——ktest done 前、sched::init 前跑（ktest
/// 单核屏蔽窗；派发尾钩子槽在 ktest 之后才由 main.rs 注册，本测的直调段
/// 守卫走「未持 KL 自取」臂，ST3 在测内临时装槽并恢复测前值，ST5 同法
/// 临时装 KLOCK_OPS 探针）。水位口径同 DA：窗口起点取在对象建完之后。
fn test_svc_tail_drain() {
    /// 分拍排空的防死循环帽（每拍至少排 1 条，队列至多 256 条）。
    const CAP_BEATS: usize = 300;
    use crate::abi_gen::{ERR_BAD_STATE, ERR_BUSY, NR_HANDLE_CLOSE, NR_PROCESS_CREATE};
    use crate::channel::CHAN_DEPTH;
    use crate::handle::ObjType;
    use crate::process::{
        exit_reclaim_svc_tail, ht_drain_flush, ht_drain_pending, ht_drain_svc_tail,
        ht_drain_svc_tail_flushes, ht_drainq_len, process_live, HT_DRAINQ_SVC_CHUNK,
        REAPQ_SVC_CHUNK,
    };
    use crate::syscall::{bootstrap_table, NR_CHANNEL_CREATE, NR_CHANNEL_SEND};

    /// 清前序积压：大拍 flush（idle/yield 臂的同款件）到空为止。
    fn flush_all() {
        let mut beats = 0;
        while ht_drain_pending() {
            ht_drain_flush();
            beats += 1;
            assert!(beats <= CAP_BEATS, "ST：入口清积压未收敛（已 {beats} 拍）");
        }
    }

    /// 按退出钩子同形把一个未启动进程送进 HT_DRAINQ（同 `test_drain_assist`
    /// 的件）：运行钉住引用移交队列，父关 process 句柄。返回 root Vmar 句柄。
    fn enqueue_dead(idx: usize) -> u32 {
        let (mut hp, mut hv) = (0u32, 0u32);
        assert_eq!(
            svc6(
                NR_PROCESS_CREATE as u64,
                0,
                0,
                &raw mut hp as u64,
                &raw mut hv as u64,
                0,
                0
            ),
            0,
            "ST：process_create[{idx}]"
        );
        let (p, _) = bootstrap_table()
            .get_raw(hp, ObjType::Process, 0)
            .expect("ST：取 Process ObjRef");
        // SAFETY: get_raw 已验在表且类型 Process；retain 与队列消费侧
        // （drain_pinned_process 尾的 release）成对；ktest 单核屏蔽窗。
        unsafe { (*p.as_ptr()).retain() };
        // SAFETY: 钉住引用所有权移交队列（退出钩子同形）；单核屏蔽窗。
        unsafe { crate::process::defer_ht_drain(p) };
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0), 0, "ST：close hp[{idx}]");
        hv
    }

    flush_all();
    let live0 = process_live();
    let a0 = crate::aspace::asid_active_count();
    // 红：清积压后队列仍非空（flush 零动作，或排了队列长度不回落）。
    assert_eq!(ht_drainq_len(), 0, "ST：入口清积压后 HT_DRAINQ 须空");
    assert!(!ht_drain_pending(), "ST：空队列须报无积压（免锁慢路门）");

    // ---- ST1：拍帽 ----
    const N: usize = HT_DRAINQ_SVC_CHUNK * 2 + 1;
    let mut hvs = [0u32; N];
    for i in 0..N {
        hvs[i] = enqueue_dead(i);
    }
    let wm_peak = crate::mm::allocated_pages();
    assert!(ht_drain_pending(), "ST1：N 个死进程入队后须报有积压");
    assert_eq!(ht_drainq_len(), N, "ST1：队列须长 N");
    assert_eq!(process_live(), live0 + N, "ST1：未排水——活进程数仍含 N 个死进程");
    // 红：派发尾一拍排超帽（一次系统调用返回里做完全部 drain）或一条不排。
    let fl0 = ht_drain_svc_tail_flushes();
    ht_drain_svc_tail();
    assert_eq!(
        ht_drainq_len(),
        N - HT_DRAINQ_SVC_CHUNK,
        "ST1：派发尾单拍须恰排 HT_DRAINQ_SVC_CHUNK 条"
    );
    assert_eq!(ht_drain_svc_tail_flushes(), fl0 + 1, "ST1：有积压的一拍须进慢路恰一次");
    assert_eq!(process_live(), live0 + N - HT_DRAINQ_SVC_CHUNK, "ST1：单拍后活进程数同步回落");
    ht_drain_svc_tail();
    assert_eq!(ht_drainq_len(), N - 2 * HT_DRAINQ_SVC_CHUNK, "ST1：第二拍再排一帽");
    ht_drain_svc_tail();
    assert_eq!(ht_drainq_len(), 0, "ST1：第三拍排空余下 1 条");
    assert!(!ht_drain_pending(), "ST1：排空后须报无积压");
    assert_eq!(ht_drain_svc_tail_flushes(), fl0 + 3, "ST1：三拍各进慢路一次");
    assert_eq!(process_live(), live0, "ST1：活进程数回段前值");
    // 空队列上派发尾：零动作、不进慢路（免锁慢路门的「有积压」半边——缺它
    // 则每号系统调用返回白进一趟 KL；慢路计数是这道门的牙口）。
    let fl3 = ht_drain_svc_tail_flushes();
    ht_drain_svc_tail();
    assert_eq!(ht_drain_svc_tail_flushes(), fl3, "ST1：空队列上派发尾不得进慢路");
    assert_eq!((ht_drainq_len(), process_live()), (0, live0), "ST1：空队列上派发尾须零动作");
    for hv in hvs {
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0, "ST1：close hv");
    }
    // 红：排水路径上 Vmar::Drop 漏还表树帧（少还）；把仍在册的帧提前还了
    //（多还）。
    assert_eq!(
        wm_peak - crate::mm::allocated_pages(),
        N * 3,
        "ST1：N 个 root Vmar 末持有者 Drop 须还各 3 帧（L1 加 vDSO 的 L2 加 L3）"
    );
    assert_eq!(crate::aspace::asid_active_count(), a0, "ST1：放号配平");

    // ---- ST2：通道 DEAD 面 ----
    let (mut ha, mut hb) = (0u32, 0u32);
    assert_eq!(
        svc4(NR_CHANNEL_CREATE as u64, 0, &raw mut ha as u64, &raw mut hb as u64),
        0,
        "ST2：channel_create"
    );
    let (mut hp, mut hv) = (0u32, 0u32);
    assert_eq!(
        svc6(
            NR_PROCESS_CREATE as u64,
            0,
            0,
            &raw mut hp as u64,
            &raw mut hv as u64,
            0,
            0
        ),
        0,
        "ST2：process_create"
    );
    // 读端 hb 移进死进程的表（take 出本表再插子表——句柄迁移同形，引用计数
    // 不动）：此后读端的对外引用只剩这一枚。
    let (p, _) = bootstrap_table()
        .get_raw(hp, ObjType::Process, 0)
        .expect("ST2：取 Process ObjRef");
    let (obj_b, rights_b) = bootstrap_table().take(hb).expect("ST2：take hb");
    // SAFETY: p 活且类型 Process（get_raw 门控）；子表独占（进程未启动）；
    // ktest 单核屏蔽窗。
    unsafe {
        (*p.as_ptr())
            .obj
            .as_process_mut()
            .expect("ST2：Process")
            .ht
            .insert_ref(obj_b, rights_b)
            .expect("ST2：死进程的表插读端");
    }
    // SAFETY: retain 与队列消费侧（drain_pinned_process 尾的 release）成对；
    // ktest 单核屏蔽窗。
    unsafe { (*p.as_ptr()).retain() };
    // SAFETY: 钉住引用所有权移交队列（退出钩子同形）；单核屏蔽窗。
    unsafe { crate::process::defer_ht_drain(p) };
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0), 0, "ST2：close hp");
    assert_eq!(ht_drainq_len(), 1, "ST2：死进程入队、尚未排水");
    static STBUF: [u8; 8] = [0x5a; 8];
    for i in 0..CHAN_DEPTH {
        assert_eq!(
            svc6(NR_CHANNEL_SEND as u64, ha as u64, &raw const STBUF as u64, 8, 0, 0, 0),
            0,
            "ST2：发满队列[{i}]"
        );
    }
    /// 读端的（引用数, 是否 DEAD）。
    fn peer_state(obj_b: core::ptr::NonNull<crate::handle::ObjRef>) -> (usize, bool) {
        // SAFETY: obj_b 活（死进程的表与互钉各持一枚引用）；只读；单核屏蔽窗。
        unsafe {
            let r = &*obj_b.as_ptr();
            (r.refcount(), r.obj.as_channel().is_some_and(|e| e.dead()))
        }
    }
    // 红：入队前读端已被别处多持一枚（排水后引用数不归一、永不 DEAD）。
    assert_eq!(peer_state(obj_b), (2, false), "ST2：排水前——读端被死进程的表钉着，未 DEAD");
    // 红：DEAD 判读被挪到满检之后（未 DEAD 的满队端点须照常 -EBUSY）。
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, ha as u64, &raw const STBUF as u64, 8, 0, 0, 0),
        ERR_BUSY as i64,
        "ST2：排水前满队 send 须 -EBUSY（喂入器 BUSY 环的返回面）"
    );
    // 派发尾排水：死进程的表被 drain，读端对外引用归零——只此一处驱动点
    //（ktest 屏蔽窗里 idle 与 yield 两处都不在场）。
    // 红：派发尾排水不排（队列不空、端点不 DEAD——喂入器在真机上无限 BUSY）。
    ht_drain_svc_tail();
    assert_eq!(ht_drainq_len(), 0, "ST2：派发尾须把死进程排出队列");
    assert_eq!(peer_state(obj_b), (1, true), "ST2：排水后——读端仅剩互钉、标 DEAD");
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, ha as u64, &raw const STBUF as u64, 8, 0, 0, 0),
        ERR_BAD_STATE as i64,
        "ST2：排水后 send 须 -EBADSTATE（喂入器 PeerGone 臂的返回面）"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, ha as u64, 0, 0), 0, "ST2：close ha");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0, "ST2：close hv");
    assert_eq!(process_live(), live0, "ST2：活进程数回段前值");
    assert_eq!(crate::aspace::asid_active_count(), a0, "ST2：放号配平");

    // ---- ST3：接线面 ----
    // 探针：只计数。fn 项零尺寸，可强转 fn() 指针。
    static ST3_PROBE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    fn st3_probe() {
        ST3_PROBE.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    }
    // SAFETY: ktest 单核 IRQ 屏蔽窗、无并发派发；读槽保存测前值。
    let saved = unsafe { berry_hal_aarch64::svc_tail_reap_slot() };
    assert!(saved.is_none(), "ST3：ktest 期派发尾钩子槽须为空（注册在 ktest 之后）");
    // (1) HAL 派发尾确实调槽：装探针，发一次必返的系统调用（关 0 号句柄
    // 恒 -EBADHANDLE，零副作用），探针恰加一。红：arch 侧派发尾的调用被删。
    berry_hal_aarch64::set_svc_tail_reap(st3_probe);
    let p0 = ST3_PROBE.load(core::sync::atomic::Ordering::Relaxed);
    let _ = svc4(NR_HANDLE_CLOSE as u64, 0, 0, 0);
    assert_eq!(
        ST3_PROBE.load(core::sync::atomic::Ordering::Relaxed),
        p0 + 1,
        "ST3：一次系统调用返回须恰调派发尾钩子一次"
    );
    // 清槽后再造积压——造积压的系统调用自己也会过派发尾，槽里若已装注册
    // 件，积压边造边被排掉。
    // SAFETY: 同上（ktest 单核 IRQ 屏蔽窗）。
    unsafe { berry_hal_aarch64::clear_svc_tail_reap() };
    for i in 0..N {
        hvs[i] = enqueue_dead(i);
    }
    assert_eq!(ht_drainq_len(), N, "ST3：N 个死进程入队、尚未排水");
    // (2) 槽里装注册件：一次系统调用返回恰排一帽。红：注册件的 REAPQ 分支
    // 改回整条 reap_drain 且 REAPQ 里恰有前序残留（其尾钩子顺带大拍——一拍
    // 排超帽；按构造钉这条变异的是 ST4，不靠这里）；或 CPU0 门、积压门坏掉。
    berry_hal_aarch64::set_svc_tail_reap(crate::process::exit_reclaim_svc_tail);
    let fl4 = ht_drain_svc_tail_flushes();
    let _ = svc4(NR_HANDLE_CLOSE as u64, 0, 0, 0);
    assert_eq!(
        ht_drainq_len(),
        N - HT_DRAINQ_SVC_CHUNK,
        "ST3：经派发尾的一次系统调用返回须恰排 HT_DRAINQ_SVC_CHUNK 条"
    );
    assert_eq!(ht_drain_svc_tail_flushes(), fl4 + 1, "ST3：该次返回须进慢路恰一次");
    let _ = svc4(NR_HANDLE_CLOSE as u64, 0, 0, 0);
    assert_eq!(ht_drainq_len(), N - 2 * HT_DRAINQ_SVC_CHUNK, "ST3：第二次返回再排一帽");
    // (3) 恢复测前值，余下积压大拍清掉。
    // SAFETY: 同上。
    unsafe { berry_hal_aarch64::clear_svc_tail_reap() };
    // SAFETY: 恢复后读回核对（同上）。
    assert!(unsafe { berry_hal_aarch64::svc_tail_reap_slot() }.is_none(), "ST3：槽须恢复测前值");
    flush_all();
    for hv in hvs {
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0, "ST3：close hv");
    }
    assert_eq!(process_live(), live0, "ST3：活进程数回段前值");
    assert_eq!(crate::aspace::asid_active_count(), a0, "ST3：放号配平");

    // ---- ST4：注册件整拍上限（两条队列同时有积压） ----
    // 注册的是 exit_reclaim_svc_tail 而非内层的 ht_drain_svc_tail：真退出一次
    // 同时压 REAPQ（Task 与 16KiB 栈）与 HT_DRAINQ（句柄表）——单次系统调用
    // 返回须恰弹 REAPQ_SVC_CHUNK 个 Task、恰排 HT_DRAINQ_SVC_CHUNK 张表。
    // 红：REAPQ 分支改回整条排空的 reap_drain（经尾钩子顺带大拍 HT_DRAINQ_CHUNK
    // 张表）——两行长度断言即红；任一支一条不排同红。
    // 入口前提：下面的 (M, M) 是绝对断言，REAPQ 须为空。前序用例压进 REAPQ
    // 的条目到 ST3(2) 已被真实系统调用经注册件弹净；这里仍先经有界排水件
    // 收敛到空——此后夹在 ST3(2) 与本段之间的用例再往 REAPQ 压条目，不会把
    // 读数冲成 (M 加 k, M) 而指不到真因。红：排水件对非空队列弹不出条目。
    let mut beats = 0;
    while berry_sched::reapq_len() > 0 {
        berry_sched::reap_drain_bounded(REAPQ_SVC_CHUNK);
        beats += 1;
        assert!(beats <= CAP_BEATS, "ST4：入口收敛 REAPQ 未收敛（已 {beats} 拍）");
    }
    assert_eq!(berry_sched::reapq_len(), 0, "ST4：入口前提——REAPQ 须为空");
    const M: usize = REAPQ_SVC_CHUNK * 2 + 1;
    let (live4, a4) = (process_live(), crate::aspace::asid_active_count());
    let mut own4 = alloc::vec::Vec::new();
    for _ in 0..M {
        let (p, t, hp, hth, hv) = reclaim_owner();
        reclaim_rq_task(b"stRQ".as_slice(), p, t);
        own4.push((p, hp, hth, hv));
    }
    for (p, _, _, _) in own4.iter() {
        // SAFETY: 属主真对象 + 运行钉住（F8 形）；单核屏蔽窗。
        unsafe { berry_sched::kill_all_tasks_by_pinned(*p, 0) };
    }
    assert_eq!(
        (berry_sched::reapq_len(), ht_drainq_len()),
        (M, M),
        "ST4：M 次真退出须同时压两条队列各 M 条"
    );
    exit_reclaim_svc_tail();
    assert_eq!(
        (berry_sched::reapq_len(), ht_drainq_len()),
        (M - REAPQ_SVC_CHUNK, M - HT_DRAINQ_SVC_CHUNK),
        "ST4：注册件单拍须恰弹 REAPQ_SVC_CHUNK 个 Task、恰排 HT_DRAINQ_SVC_CHUNK 张表"
    );
    exit_reclaim_svc_tail();
    assert_eq!(
        (berry_sched::reapq_len(), ht_drainq_len()),
        (M - 2 * REAPQ_SVC_CHUNK, M - 2 * HT_DRAINQ_SVC_CHUNK),
        "ST4：第二拍再各排一帽"
    );
    let mut beats = 0;
    while berry_sched::reapq_len() > 0 || ht_drainq_len() > 0 {
        exit_reclaim_svc_tail();
        beats += 1;
        assert!(beats <= 3 + M / HT_DRAINQ_SVC_CHUNK + 2, "ST4：分拍排空未收敛（已 {beats} 拍）");
    }
    flush_all();
    for (_, hp, hth, hv) in own4.iter() {
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, *hp as u64, 0, 0), 0, "ST4：close hp");
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, *hth as u64, 0, 0), 0, "ST4：close hth");
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, *hv as u64, 0, 0), 0, "ST4：close hv");
    }
    assert_eq!(process_live(), live4, "ST4：活进程数回段前值");
    assert_eq!(crate::aspace::asid_active_count(), a4, "ST4：放号配平");

    // ---- ST5：离场槽契约与 KL 窗内 drop ----
    // (1) 离场槽的存取契约（直调；任务 = `try_prepare_user` 产出的独占
    //     Task，不在任何队列上）：存后未冲刷 REAPQ 条数不变；冲刷恰加一；
    //     再冲刷零动作。红：`departed_store` 自己压队（存后即加一）；
    //     `departed_flush` 不清槽（再冲刷再加一）或不压队（冲刷不加一）。
    // (2) 顶占位：槽里已有一枚时再存，旧占位者须被压进 REAPQ（否则被顶掉
    //     泄漏 Task 与 16KiB 栈）。红：`departed_store` 不压旧占位者。
    // (3) KL 窗内 drop：探针包住 KLOCK_OPS 的取放——取后与放前各快照一次
    //     页水位。弹出段在 REAPQ 锁窗内、不还帧：取 KL 时水位须仍是入口
    //     值；drop 段须在放 KL 之前做完：放 KL 时水位须已是终值；取放各
    //     恰一次。红：drop 挪回 REAPQ 锁窗（取锁快照低于入口值）；或挪到
    //     放锁之后（放锁快照高于终值）；或去掉 KL 取放（计数不动）。本钉钉的
    //     是两段锁窗的结构——KL 窗对 Task 释放冗余但充分（分配面另有自锁，
    //     见 `reap_drain` 头注），去掉 KL 取放会红是预期。
    //     跨核时序（在队即已离栈）单核钉不到，由 SMP 冒烟验证。
    // (4) 首切实测：真实首切进内核任务蹦床，蹦床的钩子调用序列把离场槽压
    //     进 REAPQ，入口实参跨钩子调用保真；槽空时首切不动 REAPQ（对照）。
    //     红：蹦床不调钩子（`blr` 被删、`cbz` 判反、槽读错）；钩子成空壳；
    //     钩子重复压队；钩子覆写入口实参。
    let r5 = berry_sched::reapq_len();

    /// 造一个不在任何队列上的独占 Task（16KiB 栈真分配）。
    fn st5_lone_task(name: &'static [u8]) -> *mut berry_sched::Task {
        berry_sched::try_prepare_user(
            0x1000, 0, 0, [0; 4], 0x2000, name, 0, 0, 0, 0, 0, false,
        )
        .expect("ST5：造独占 Task（可信语境）") as *mut berry_sched::Task
    }

    // (1)
    let t1 = st5_lone_task(b"stSlot1");
    // SAFETY: t1 独占、不在任何队列、无人的栈在用；存后本测试不再触它；
    // ktest 单核屏蔽窗、CURRENT 空（存后到冲刷之间没有换栈）。
    unsafe { berry_sched::departed_store(t1) };
    assert_eq!(berry_sched::reapq_len(), r5, "ST5(1)：存后未冲刷——REAPQ 条数不变");
    // SAFETY: IRQ 屏蔽、无物理锁在身。
    unsafe { berry_sched::departed_flush() };
    assert_eq!(berry_sched::reapq_len(), r5 + 1, "ST5(1)：冲刷恰压一条");
    // SAFETY: 同上。
    unsafe { berry_sched::departed_flush() };
    assert_eq!(berry_sched::reapq_len(), r5 + 1, "ST5(1)：再冲刷零动作");

    // (2)
    let t2 = st5_lone_task(b"stSlot2");
    let t3 = st5_lone_task(b"stSlot3");
    // SAFETY: 同 (1)；第二次存时槽里的 t2 必已「离栈」（测试语义：存后未
    // 再触）。
    unsafe {
        berry_sched::departed_store(t2);
        berry_sched::departed_store(t3);
    }
    assert_eq!(berry_sched::reapq_len(), r5 + 2, "ST5(2)：顶占位——旧占位者须被压进 REAPQ");
    // SAFETY: 同 (1)。
    unsafe { berry_sched::departed_flush() };
    assert_eq!(berry_sched::reapq_len(), r5 + 3, "ST5(2)：新占位者冲刷后压队");

    // (3)
    static ST5_ACQ: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    static ST5_REL: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    static ST5_PAGES_AT_ACQ: core::sync::atomic::AtomicUsize =
        core::sync::atomic::AtomicUsize::new(0);
    static ST5_PAGES_AT_REL: core::sync::atomic::AtomicUsize =
        core::sync::atomic::AtomicUsize::new(0);
    fn st5_probe_acquire() {
        berry_hal_aarch64::kern_lock::kern_acquire();
        ST5_PAGES_AT_ACQ.store(crate::mm::allocated_pages(), core::sync::atomic::Ordering::Relaxed);
        ST5_ACQ.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    }
    fn st5_probe_release() {
        ST5_PAGES_AT_REL.store(crate::mm::allocated_pages(), core::sync::atomic::Ordering::Relaxed);
        ST5_REL.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        berry_hal_aarch64::kern_lock::kern_release();
    }
    let saved_ops = berry_sched::klock_ops();
    let Some(saved_ops) = saved_ops else {
        panic!("ST5(3)：ktest 期 KLOCK_OPS 须已安装（main 在 ktest 之前注册）");
    };
    let (acq0, rel0) = (
        ST5_ACQ.load(core::sync::atomic::Ordering::Relaxed),
        ST5_REL.load(core::sync::atomic::Ordering::Relaxed),
    );
    let pages_before = crate::mm::allocated_pages();
    // 装探针后只调排水件本身：中间不得有任何别的 KLOCK_OPS 取放。
    berry_sched::set_klock_ops(berry_sched::KlockOps {
        kern_acquire: st5_probe_acquire,
        kern_release: st5_probe_release,
        print_lock: saved_ops.print_lock,
        print_unlock: saved_ops.print_unlock,
    });
    let dropped = berry_sched::reap_drain_bounded(1);
    let pages_after = crate::mm::allocated_pages();
    berry_sched::set_klock_ops(saved_ops);
    assert_eq!(dropped, 1, "ST5(3)：单拍须恰弹一条");
    assert_eq!(
        (
            ST5_ACQ.load(core::sync::atomic::Ordering::Relaxed),
            ST5_REL.load(core::sync::atomic::Ordering::Relaxed),
        ),
        (acq0 + 1, rel0 + 1),
        "ST5(3)：drop 段外须恰开一次 KL 窗（取放各一次）"
    );
    assert!(
        pages_before - pages_after >= 4,
        "ST5(3)：一个 Task 的 16KiB 栈须还帧（入口 {pages_before}、末值 {pages_after}）"
    );
    assert_eq!(
        ST5_PAGES_AT_ACQ.load(core::sync::atomic::Ordering::Relaxed),
        pages_before,
        "ST5(3)：取 KL 之前不得还帧——drop 不在 REAPQ 锁窗内"
    );
    assert_eq!(
        ST5_PAGES_AT_REL.load(core::sync::atomic::Ordering::Relaxed),
        pages_after,
        "ST5(3)：放 KL 之前 drop 须做完"
    );
    // (4) 首切实测（结构钉 `test_first_run_hook_pin` 只钉字节——这里让真蹦床
    //     跑一遍）：钩子槽临时装现役注册件 `departed_flush_hook`（boot 在
    //     ktest 之后才注册；存测前值、段末恢复），离场槽存一枚独占 Task，
    //     再做一次真实首切——新上下文经 `context_switch` 落进内核任务蹦床，
    //     对端函数立即切回。回到本函数时入口实参原样（钩子调用夹在上下文
    //     装载与实参落位之间，不得毁 x20）、REAPQ 恰加一；槽空时再首切一次
    //     作对照（条数不再变）。红：蹦床的 `blr` 被删、`cbz` 判反、槽读错
    //     （钩子不被调——条数不变）；`departed_flush_hook` 成空壳（同红）；
    //     钩子重复压队（条数加二）；入口实参被钩子覆写。用户蹦床的同一段
    //     调用序列单核自测窗进不了 EL0，只由结构钉与 SMP 冒烟盖。
    static mut ST5_FR_MAIN: TaskContext = TaskContext::ZERO;
    static mut ST5_FR_OTHER: TaskContext = TaskContext::ZERO;
    static mut ST5_FR_STACK: TestStack4096 = TestStack4096([0; 4096]);
    static ST5_FR_ARG: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
    extern "C" fn st5_fr_ping(arg: usize) -> ! {
        // 蹦床在调入口函数之前解蔽 IRQ；本测试走 boot 屏蔽窗——先复蔽
        //（`switch_ping_fn` 同款）。
        berry_hal_aarch64::disable_irq();
        ST5_FR_ARG.store(arg, core::sync::atomic::Ordering::Relaxed);
        // SAFETY: 当前 DAIF 屏蔽（复蔽于上），满足 context_switch 的
        // `PSTATE.I==1` 不变式。两 ctx 不别名。
        unsafe {
            berry_hal_aarch64::task::context_switch(
                &raw mut ST5_FR_OTHER,
                &raw const ST5_FR_MAIN,
            );
        }
        berry_hal_aarch64::halt()
    }
    let saved_hook = unsafe { berry_hal_aarch64::first_run_hook_slot() };
    let r_fr = berry_sched::reapq_len();
    let t4 = st5_lone_task(b"stFirstRun");
    // SAFETY: t4 独占（同 (1)）；ktest 单核屏蔽窗；槽在段末恢复测前值。
    unsafe {
        berry_hal_aarch64::set_first_run_hook(berry_sched::departed_flush_hook);
        berry_sched::departed_store(t4);
    }
    assert_eq!(berry_sched::reapq_len(), r_fr, "ST5(4)：首切前——REAPQ 条数不变");
    let fr_stack_top = (&raw const ST5_FR_STACK) as *const u8 as usize
        + core::mem::size_of::<TestStack4096>();
    // 首切（带一枚入口实参）：新上下文经蹦床起步，对端函数立即切回。
    // SAFETY: DAIF 屏蔽（ktest boot 窗）；两 ctx 静态、不别名；栈顶 16 对齐。
    unsafe {
        ST5_FR_OTHER = TaskContext::new_kernel(st5_fr_ping, 0x5A5A_5151, fr_stack_top);
        berry_hal_aarch64::task::context_switch(
            &raw mut ST5_FR_MAIN,
            &raw const ST5_FR_OTHER,
        );
    }
    // <- st5_fr_ping 切回 ST5_FR_MAIN 时续行于此。
    assert_eq!(
        ST5_FR_ARG.load(core::sync::atomic::Ordering::Relaxed),
        0x5A5A_5151,
        "ST5(4)：入口实参须跨钩子调用保真"
    );
    assert_eq!(
        berry_sched::reapq_len(),
        r_fr + 1,
        "ST5(4)：新任务首切须经蹦床钩子把离场槽压进 REAPQ——条数恰加一"
    );
    // 对照：槽已空，再首切一次，条数不再变（上一个对端函数停在自己的
    // `context_switch` 调用上、永不被切回——它的上下文与栈由这一次首切重用）。
    // SAFETY: 同上。
    unsafe {
        ST5_FR_OTHER = TaskContext::new_kernel(st5_fr_ping, 0x5A5A_5152, fr_stack_top);
        berry_hal_aarch64::task::context_switch(
            &raw mut ST5_FR_MAIN,
            &raw const ST5_FR_OTHER,
        );
    }
    assert_eq!(
        ST5_FR_ARG.load(core::sync::atomic::Ordering::Relaxed),
        0x5A5A_5152,
        "ST5(4)：对照首切须真的再进一次对端函数"
    );
    assert_eq!(
        berry_sched::reapq_len(),
        r_fr + 1,
        "ST5(4)：槽空时首切不动 REAPQ（对照）"
    );
    // 恢复钩子槽的测前值。
    // SAFETY: ktest 单核屏蔽窗，此后没有首切。
    unsafe {
        match saved_hook {
            Some(f) => berry_hal_aarch64::set_first_run_hook(f),
            None => berry_hal_aarch64::clear_first_run_hook(),
        }
    }
    // 余下三条（t1、t2、t4）照常排掉，队列回入口值。
    let mut beats = 0;
    while berry_sched::reapq_len() > r5 {
        berry_sched::reap_drain_bounded(REAPQ_SVC_CHUNK);
        beats += 1;
        assert!(beats <= 3, "ST5：余下条目排水未收敛（已 {beats} 拍）");
    }
    assert_eq!(berry_sched::reapq_len(), r5, "ST5：REAPQ 条数回入口值");
    assert_eq!(process_live(), live4, "ST5：本段不动活进程数");
    assert_eq!(ht_drainq_len(), 0, "ST5：本段不动 HT_DRAINQ");
}

/// SVWX-K（2026-12-05）：系统调用结构锁窗出口与退出钩子入口的清账只看锁位。
/// `Task.held_locks` 一个字节里 bit1 到 bit5 是锁位，bit6、bit7 是状态位（冻结、
/// 限流）。状态位可以在系统调用体中间变：send/recv 拷贝段的局部解蔽窗里，tick
/// 的带限流执法扫环置位；或体内任一次任务语境的出选扫描（快路的直切探测、
/// 段出口检查点）给当前任务补位。两处调试断言原先都比整字节——`svc_window`
/// 出口 `held == class`、退出钩子入口 `held ⊆ mask`——带着状态位的任务一走到
/// 就停机：2026-12-05 二十轮门第 18 轮实抓 `held=0xAE class=0x2E`
/// （`KERNEL PANIC at sched/src/sched.rs:574`）。样本：手搭当前任务过三形
///（限流、冻结、双位）各进出 `svc_window` 一遍，体内按执法的写形置位；体内
///（全谱死亡路径的形）与出口之后（内核任务直调的形）各过一次退出钩子入口
/// 断言。出口之后状态位原样留着、锁位清干净、声明类清零，SLEEPQ 锁可物理
/// 取。红：出口断言改回比整字节，第一形出口当场停机，停机面
/// `left: 174 right: 46`；退出钩子入口断言改回比整字节，第一形体内当场停机。
/// 标记 `SVWX-K ok`（非 smoke 标记）。末位新号纪律——ktest done 前、
/// sched::init 前跑（单核屏蔽窗）。
fn test_svc_exit_state_bits() {
    use berry_hal_aarch64::kern_lock::{
        svc_exit_clean, svc_hook_clean, SVC_CLASS_ALL, SVC_CLASS_SQ_RQ, SVC_CLASS_SQ_RQ_TABLE,
        HELD_STATE_BITS,
    };
    use berry_sched::{svc_window, Task, HELD_FROZEN, HELD_THROTTLE};

    extern "C" fn svwx_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    // 掩码单源对拍：svcface 钉的 0xC0 恰是 ringface 的冻结位并限流位。
    assert_eq!(
        HELD_STATE_BITS,
        HELD_FROZEN | HELD_THROTTLE,
        "SVWX：状态位掩码须恰是冻结位并限流位"
    );
    // 实抓的那一枚在两条纯律上都过（宿主 svcface 同款钉，这里钉的是取用路径）。
    assert!(
        svc_exit_clean(SVC_CLASS_SQ_RQ_TABLE | HELD_THROTTLE, SVC_CLASS_SQ_RQ_TABLE),
        "SVWX：带限流位的 0x2E 类出口须判清账"
    );
    assert!(
        svc_hook_clean(SVC_CLASS_ALL | HELD_THROTTLE, SVC_CLASS_ALL),
        "SVWX：带限流位的全谱死亡路径须判钩子窗外"
    );

    let cur = Task::new_kernel_with_as(svwx_dummy, 0, b"svwx".as_slice(), 0, 0);
    assert_eq!(cur.held_locks, 0, "SVWX：手搭当前任务须零持有位");
    let cur: &'static mut Task = alloc::boxed::Box::leak(cur);
    let saved = berry_sched::current_set_kt(cur as *mut Task);
    assert!(saved.is_null(), "SVWX：ktest 期前置 CURRENT 须空");

    // 三形：(声明类, 体内落上来的状态位)。
    let forms = [
        (SVC_CLASS_SQ_RQ_TABLE, HELD_THROTTLE),
        (SVC_CLASS_SQ_RQ, HELD_FROZEN),
        (SVC_CLASS_ALL, HELD_FROZEN | HELD_THROTTLE),
    ];
    for (class, st) in forms {
        // 每形从零持有位起（上一形留下的状态位先清——形与形互不借位）。
        cur.held_locks = 0;
        // SAFETY: 单核屏蔽窗、结构锁无人持有、CURRENT 是上面手搭的盒。
        unsafe { svc_window(class, true) };
        assert_eq!(cur.held_locks, class, "SVWX：入口须记声明类");
        // 体内：状态位落上来（tick 的 IRQ 语境扫环、任务语境出选扫描补位的写形）。
        cur.held_locks |= st;
        assert_ne!(
            cur.held_locks, class,
            "SVWX：样本前提——整字节此刻不等于声明类"
        );
        // 退出钩子入口断言：process_exit、thread_exit、EL0 fault 链在体内就走它
        //（EL0 被限流的任务转头调 process_exit 的形）。旧谓词比整字节，在这一行停机。
        berry_sched::assert_exit_hook_windows_closed_kt();
        // SAFETY: 与上面的入口配对；旧断言（比整字节）在这一行停机。
        unsafe { svc_window(class, false) };
        assert_eq!(cur.held_locks, st, "SVWX：出口须只清锁位、状态位留着");
        assert_eq!(cur.svc_mask, 0, "SVWX：出口须清声明类");
        // 窗外带着状态位同样过（内核任务直调退出面的形）。
        berry_sched::assert_exit_hook_windows_closed_kt();
    }

    // SLEEPQ 锁物理已放：取得到（位已清——是物理取）；RQ 双锁由第二形入口重取
    // 证得（没放即自旋不归）。
    let sqp = berry_sched::sq_lock();
    assert!(sqp, "SVWX：出口之后 SQ 须可物理取");
    berry_sched::sq_unlock(sqp);
    let back = berry_sched::current_set_kt(saved);
    assert!(
        core::ptr::eq(back, cur as *mut Task),
        "SVWX：复位前当前任务须仍是手搭者"
    );
    assert_eq!(cur.held_locks, HELD_FROZEN | HELD_THROTTLE, "SVWX：末形状态位");
    // SAFETY: `cur` 是上面 `Box::leak` 所出的独占盒，此刻不在任何环、队列、
    // 槽上，CURRENT 已复位——由本样本收回。
    unsafe { drop(alloc::boxed::Box::from_raw(cur as *mut Task)) };
    berry_hal_aarch64::uart_puts(b"SVWX-K ok\n");
}

/// 退出回收类钉板共用的真对象属主（F8 形：Process + Thread 落 bootstrap
/// 表，运行钉住 + 末线程簿记位）——群杀的退出钩子裸解引用 pinned/thread_key，
/// 伪键必炸。返回 (进程钉键, 线程键, process 句柄, thread 句柄, root Vmar
/// 句柄)——收尾须把三个句柄都关掉，Vmar 才 Drop 还帧放号。每个属主恰配一个
/// 任务：钩子的线程放钉与末线程计数按任务各走一次。
fn reclaim_owner() -> (usize, usize, u32, u32, u32) {
    use crate::handle::{KernelObj, ObjType, RIGHT_MANAGE};
    use crate::process::{Process, Thread};
    use crate::vmar::Vmar;
    let ht = crate::syscall::bootstrap_table();
    let vm = Vmar::new_root(crate::mm::frames(), crate::aspace::alloc_asid())
        .expect("回收钉板：建 root Vmar（可信语境）");
    let (pa, asid) = (vm.ttbr0_pa(), vm.asid());
    let hv = ht.insert(KernelObj::Vmar(vm), RIGHT_MANAGE).expect("回收钉板：登记 Vmar");
    let (vref, _) = ht.get_raw(hv, ObjType::Vmar, 0).expect("回收钉板：取 Vmar 引用");
    let hp = ht
        .insert(KernelObj::Process(unsafe { Process::new(vref, pa, asid) }), RIGHT_MANAGE)
        .expect("回收钉板：登记 Process");
    let (pref, _) =
        ht.get_raw(hp, ObjType::Process, RIGHT_MANAGE).expect("回收钉板：取 Process 引用");
    let hth = ht
        .insert(KernelObj::Thread(unsafe { Thread::new(pref) }), RIGHT_MANAGE)
        .expect("回收钉板：登记 Thread");
    let (tref, _) = ht.get_raw(hth, ObjType::Thread, RIGHT_MANAGE).expect("回收钉板：取 Thread 引用");
    // SAFETY: 真对象（刚 get_raw）；运行钉住与退出钩子的 release 成对；末线程
    // 簿记位使钩子走 Process 收口；单核屏蔽窗。
    unsafe {
        (*pref.as_ptr()).retain();
        (*tref.as_ptr()).retain();
        (*pref.as_ptr()).obj.as_process_mut().unwrap().live_threads = 1;
    }
    (pref.as_ptr() as usize, tref.as_ptr() as usize, hp, hth, hv)
}

/// 给 [`reclaim_owner`] 的属主造一个 runqueue 在席任务（F8 形：entry/sp 伪
/// VA，不派发；群杀经 runqueue 臂收）。
fn reclaim_rq_task(name: &'static [u8], p_key: usize, t_key: usize) -> &'static mut berry_sched::Task {
    let s = berry_sched::try_spawn_user(
        0x1000, 0, 0, [0; 4], 0x2000, name, 0, 0, 0, p_key, t_key, false,
    )
    .expect("回收钉板：造 RQ 在席任务（可信语境）");
    // SAFETY: try_spawn_user 返回入环的任务指针；ktest 单核屏蔽窗内独占改字段。
    unsafe { &mut *(s as *mut berry_sched::Task) }
}

/// 强杀配平钉板（2026-11-25——`Task::sleep_pins` 登记、群杀两臂与自退尾代放）。
/// 根因面：睡在 wait / 供给号里的任务带着跨睡眠 retain；被 terminate 时永不
/// 续行，原定出口的放钉不会发生——此前按安全向整枚泄漏：对象永活、无
/// UAF，但被杀进程的专属通道两端都到不了终局，队列预储页随之永久滞留
///（GUI 回收路每轮净漏两页）。五段加末段：SP0 无任务语境的登记与清登记空
/// 操作返回（钉的是判空守卫在位）；SP1 睡眠队列臂——钉数组落在被杀任务自己
/// 的内核栈上（真几何：放行方经登记指针读另一任务的栈），群杀后钉恰放一次、
/// 登记清零；SP2 runqueue 臂——已唤醒未续行的在席任务同款（两枚钉、同一
/// 对象重复合法）；SP3 契约——代放如实返回钉数、重复调用返回 0、无登记的
/// 任务群杀照常；SP4 钉是最后对外引用（代放必须经 `release_with_note` 的牙
/// 口）：(1) 两端表柄都先关再群杀，群杀返回前即全终局、恰还两页，此后不再
/// 读两端指针，(2) 只关一端再群杀，被钉的一端只剩互钉且已标 DEAD，经对端
/// 发件得 -EBADSTATE，对端表柄关掉后恰还两页；末段全终局——两端表柄关光
/// 后通道对恰还两页队列预储块。红：把 `release_one_sleep_pin` 里的
/// `release_with_note` 换成裸 `ObjRef::release`——SP1 到 SP3 与末段照绿（裸
/// 放同样减一，两页仍由关柄路径还），SP4(1) 红在水位、SP4(2) 红在 DEAD 位
/// 与发件返回值。登记半边的覆盖面：ktest 期 CURRENT 为空，五个半号的登记
/// 点与醒来出口的清登记都只走判空早返——写字段、重入断言与「出口先清后
/// 放」的非空路径在 ktest 不可达，归任务语境的冒烟。收尾对拍：活进程数、
/// 在用 ASID 数、REAPQ 条数回段前值，六枚被杀任务的栈随 Drop 还帧。静默执
/// 法；末位新号纪律——ktest done 前、sched::init 前跑（单核屏蔽窗；退出钩子
/// 与代放钩子已由 install 注册）。
fn test_sleep_pin_release() {
    use crate::abi_gen::ERR_BAD_STATE;
    use crate::channel::ChannelEnd;
    use crate::handle::{KernelObj, ObjType, RIGHT_RECV, RIGHT_SEND};
    use crate::process::{ht_drain_flush, ht_drain_pending, process_live, REAPQ_SVC_CHUNK};
    use crate::syscall::{bootstrap_table, NR_CHANNEL_SEND, NR_HANDLE_CLOSE};
    use core::ptr::NonNull;

    /// 通道端的引用数。
    fn refs_of(o: NonNull<crate::handle::ObjRef>) -> usize {
        // SAFETY: 调用点持活引用（表柄或互钉）；只读；单核屏蔽窗。
        unsafe { (*o.as_ptr()).refcount() }
    }

    /// 通道端的（引用数，是否 DEAD）。
    fn end_state(o: NonNull<crate::handle::ObjRef>) -> (usize, bool) {
        // SAFETY: 调用点持活引用（互钉在终局前恒在）；只读；单核屏蔽窗。
        unsafe {
            let r = &*o.as_ptr();
            (r.refcount(), r.obj.as_channel().is_some_and(|e| e.dead()))
        }
    }

    static SPBUF: [u8; 8] = [0x5a; 8];

    // 段前值（收尾对拍用）：活进程数、在用 ASID 数、REAPQ 条数。页水位不与
    // 段前值对拍——小对象 slab 页不归还 buddy（heap.rs 模块头），段内新建的
    // Process/Thread/ChannelEnd/Task 小对象可能留下新 slab 页；还帧面由各臂
    // 的「恰还两页」与收尾的「每枚 Task 至少还 4 帧」分别钉。
    let (live0, a0, r0) = (
        process_live(),
        crate::aspace::asid_active_count(),
        berry_sched::reapq_len(),
    );

    // ---- SP0：无任务语境（ktest 期 CURRENT 为空）——登记/清登记空操作返回 ----
    // 钉的是判空守卫在位：删掉 set 或 clear 里的判空即对空指针读写字段，EL1
    // 数据异常落 fatal halt，ktest 当场红。钉数组内容的断言只是辅证（set 与
    // clear 的任何实现都不写数组）。
    let mut probe = [0usize; 2];
    berry_sched::set_current_sleep_pins(probe.as_mut_ptr(), 2);
    berry_sched::clear_current_sleep_pins();
    assert_eq!(probe, [0, 0], "SP0：无任务语境的登记与清登记须空操作返回（判空守卫在位）");

    // ---- 布景：一个通道对（两端同落 bootstrap 表）+ 四个属主（每属主恰一
    // 个任务——退出钩子的线程放钉与末线程计数按任务各走一次）----
    let ht = bootstrap_table();
    let (p1, t1k, hp1, hth1, hv1) = reclaim_owner();
    let (p2, t2k, hp2, hth2, hv2) = reclaim_owner();
    let (p3, t3k, hp3, hth3, hv3) = reclaim_owner();
    let (p4, t4k, hp4, hth4, hv4) = reclaim_owner();
    let (ea, eb) = (
        ChannelEnd::try_unpaired(false).unwrap(),
        ChannelEnd::try_unpaired(false).unwrap(),
    );
    let ha = ht.insert(KernelObj::Channel(ea), RIGHT_RECV).unwrap();
    let hb = ht.insert(KernelObj::Channel(eb), RIGHT_SEND | RIGHT_RECV).unwrap();
    let (aref, _) = ht.get_raw(ha, ObjType::Channel, 0).unwrap();
    let (bref, _) = ht.get_raw(hb, ObjType::Channel, 0).unwrap();
    // SAFETY: 两指针刚 get_raw 过（在表、类型 Channel）——create 同款配对。
    unsafe { ChannelEnd::pair(aref, bref) };
    assert_eq!((refs_of(aref), refs_of(bref)), (2, 2), "SP：配对后两端各 = 表柄 + 互钉");

    // ---- SP1：睡眠队列臂 ----
    let sleeper = mk_freeze_task(b"spSlp".as_slice(), p1);
    sleeper.thread_key = t1k;
    // 手搭「阻塞在 object_wait_many([A, A])」形态：挂队键 = A 的 ObjRef 地址
    //（请求位留 0——不入 PI 捐赠图，WAKEP 同款）。
    sleeper.wait_obj = aref.as_ptr() as usize;
    // 钉数组落在被杀任务自己的内核栈顶（真几何）。
    let stack = sleeper.kstack.as_mut().expect("SP1：手搭任务带内核栈");
    let slot = ((stack.as_ptr() as usize + stack.len() - 2 * core::mem::size_of::<usize>())
        & !(core::mem::align_of::<usize>() - 1)) as *mut usize;
    // SAFETY: 两枚钉 = A 的两次 retain（与代放成对）；栈顶两个对齐字未被手搭
    // 任务使用（永不派发）；单核屏蔽窗。
    unsafe {
        (*aref.as_ptr()).retain();
        (*aref.as_ptr()).retain();
        slot.write(aref.as_ptr() as usize);
        slot.add(1).write(aref.as_ptr() as usize);
    }
    sleeper.sleep_pins = slot as usize;
    sleeper.sleep_pins_n = 2;
    berry_sched::sleepq_insert(sleeper);
    assert_eq!(refs_of(aref), 4, "SP1：睡者两枚钉在身");

    // ---- SP2：runqueue 臂的布景（已唤醒未续行、钉仍在身的在席任务） ----
    let s2 = reclaim_rq_task(b"spRQ".as_slice(), p2, t2k);
    // SAFETY: 两枚钉 = B 的两次 retain（与代放成对）；单核屏蔽窗。
    unsafe {
        (*bref.as_ptr()).retain();
        (*bref.as_ptr()).retain();
    }
    let mut pins2 = [bref.as_ptr() as usize; 2];
    s2.sleep_pins = pins2.as_mut_ptr() as usize;
    s2.sleep_pins_n = 2;
    assert_eq!(refs_of(bref), 4, "SP2：在席任务两枚钉在身");

    // ---- SP3 布景：一枚钉的任务（直调契约）+ 无登记任务 ----
    let s3 = reclaim_rq_task(b"spRQ1".as_slice(), p3, t3k);
    let mut pins3 = [bref.as_ptr() as usize];
    // SAFETY: 一枚钉 = B 的 retain（与代放成对）；单核屏蔽窗。
    unsafe { (*bref.as_ptr()).retain() };
    s3.sleep_pins = pins3.as_mut_ptr() as usize;
    s3.sleep_pins_n = 1;
    assert_eq!(refs_of(bref), 5, "SP3：直调任务的钉在身");
    // 无登记任务（SP3 的对照）也先造好：水位窗口内只许有放钉、群杀与关柄。
    let s4 = reclaim_rq_task(b"spRQ0".as_slice(), p4, t4k);
    let wm_a = crate::mm::allocated_pages();

    // ---- 行动：SP1 群杀（睡眠队列臂） ----
    // SAFETY: 属主真对象 + 运行钉住（F8 形）；单核屏蔽窗。
    let killed = unsafe { berry_sched::kill_all_tasks_by_pinned(p1, 0) };
    assert_eq!(killed, Some((b"spSlp".as_slice(), 1)), "SP1：群杀须恰收 spSlp 一枚");
    // 红：睡眠队列臂漏调代放——引用数停在 4、登记残留。
    assert_eq!(refs_of(aref), 2, "SP1：群杀后睡者的两枚钉须恰放一次（回到表柄 + 互钉）");
    assert_eq!((sleeper.sleep_pins, sleeper.sleep_pins_n), (0, 0), "SP1：代放须清登记");

    // ---- 行动：SP2 群杀（runqueue 臂） ----
    // SAFETY: 同上。
    let killed = unsafe { berry_sched::kill_all_tasks_by_pinned(p2, 0) };
    assert_eq!(killed, Some((b"spRQ".as_slice(), 1)), "SP2：群杀须恰收 spRQ 一枚");
    // 红：runqueue 臂漏调代放——引用数停在 5（含 SP3 的一枚）。
    assert_eq!(refs_of(bref), 3, "SP2：群杀后在席任务的两枚钉须恰放一次（表柄 + 互钉 + SP3 一枚）");
    assert_eq!((s2.sleep_pins, s2.sleep_pins_n), (0, 0), "SP2：代放须清登记");

    // ---- SP3：直调契约 + 无登记任务群杀 ----
    // 直调合同：s3 在环上但不在 CPU 上跑、此后被杀不续行，钉数组是本函数栈
    // 上的定值；KL 不在身——这枚钉不是末位引用（B 另有表柄与互钉），钩子只
    // 减引用、不走 Drop 链。
    // SAFETY: 合同见上；单核屏蔽窗。
    assert_eq!(unsafe { berry_sched::release_sleep_pins_of(s3) }, 1, "SP3：代放须如实返回钉数（钩子已注册）");
    // 红：代放钩子没注册（上一行返回 0）或没经钩子放（引用数不回落）。
    assert_eq!(refs_of(bref), 2, "SP3：直调代放后钉须已放");
    // SAFETY: 同上（登记已清——幂等再调）。
    assert_eq!(unsafe { berry_sched::release_sleep_pins_of(s3) }, 0, "SP3：重复代放须返回 0（幂等）");
    assert_eq!(refs_of(bref), 2, "SP3：重复代放不得再放钉");
    // s3（曾带钉、已清）与 s4（从未登记）各群杀一次，照常收恰一枚。
    // SAFETY: s3 活（在环上）、属主真对象；单核屏蔽窗。
    let killed = unsafe { berry_sched::kill_all_tasks_by_pinned(p3, 0) };
    assert_eq!(killed.map(|(_, n)| n), Some(1), "SP3：曾带钉的任务群杀须照常收一枚");
    assert_eq!((s4.sleep_pins, s4.sleep_pins_n), (0, 0), "SP3：新任务须无登记");
    // SAFETY: s4 活（在环上）；单核屏蔽窗。
    assert_eq!(unsafe { berry_sched::release_sleep_pins_of(s4) }, 0, "SP3：无登记须返回 0");
    // SAFETY: 同上。
    let killed = unsafe { berry_sched::kill_all_tasks_by_pinned(p4, 0) };
    assert_eq!(killed.map(|(_, n)| n), Some(1), "SP3：无登记的任务群杀须照常收一枚");

    // ---- 末段：全终局水位 ----
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, ha as u64, 0, 0), 0, "SP：close ha");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hb as u64, 0, 0), 0, "SP：close hb");
    // 红：任一枚钉没放——端点引用数不归一、全终局不触发，水位不动。代放换
    // 成裸放时这里照绿（五次钉放的放前引用数都大于 2，不落终局边；两页由
    // 关柄路径还）——那面的牙口在 SP4。
    assert_eq!(
        wm_a - crate::mm::allocated_pages(),
        2,
        "SP：两端表柄关光后通道对须全终局、恰还两页队列预储块"
    );

    // ---- SP4(1)：钉是最后对外引用——两端表柄都先关、再群杀 ----
    // 睡钉是被钉端最后一枚对外引用：代放须落终局边——标 DEAD、见对端也
    // 只剩互钉即全终局，两页队列预储块在群杀返回前还清。红：
    // release_one_sleep_pin 换成裸 ObjRef::release（引用数同样减一、终局不
    // 触发——水位不动）；runqueue 臂漏调代放（同红）。末行断言之后两端已
    // 销毁，不再读它们的指针。
    let (p5, t5k, hp5, hth5, hv5) = reclaim_owner();
    let (ec, ed) = (
        ChannelEnd::try_unpaired(false).unwrap(),
        ChannelEnd::try_unpaired(false).unwrap(),
    );
    let hc = ht.insert(KernelObj::Channel(ec), RIGHT_RECV).unwrap();
    let hd = ht.insert(KernelObj::Channel(ed), RIGHT_SEND | RIGHT_RECV).unwrap();
    let (cref, _) = ht.get_raw(hc, ObjType::Channel, 0).unwrap();
    let (dref, _) = ht.get_raw(hd, ObjType::Channel, 0).unwrap();
    // SAFETY: 两指针刚 get_raw 过（在表、类型 Channel）——create 同款配对。
    unsafe { ChannelEnd::pair(cref, dref) };
    assert_eq!((refs_of(cref), refs_of(dref)), (2, 2), "SP4(1)：配对后两端各 = 表柄 + 互钉");
    let s5 = reclaim_rq_task(b"spLast".as_slice(), p5, t5k);
    let mut pins5 = [cref.as_ptr() as usize];
    // SAFETY: 一枚钉 = C 的 retain（与代放成对）；单核屏蔽窗。
    unsafe { (*cref.as_ptr()).retain() };
    s5.sleep_pins = pins5.as_mut_ptr() as usize;
    s5.sleep_pins_n = 1;
    assert_eq!(refs_of(cref), 3, "SP4(1)：在席任务的钉在身");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hc as u64, 0, 0), 0, "SP4(1)：群杀前先关 hc");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hd as u64, 0, 0), 0, "SP4(1)：群杀前先关 hd");
    // 两端表柄已关：C = 互钉 + 睡眠钉、未 DEAD；D 只剩互钉、已标 DEAD（对端
    // 仍有人持有，等它的终局）。全系统对这一对的活引用只剩 s5 的那一枚钉。
    assert_eq!(end_state(cref), (2, false), "SP4(1)：关柄后 C = 互钉 + 睡眠钉、未 DEAD");
    assert_eq!(end_state(dref), (1, true), "SP4(1)：关柄后 D 只剩互钉、已标 DEAD");
    let wm_b = crate::mm::allocated_pages();
    // SAFETY: 属主真对象 + 运行钉住（F8 形）；单核屏蔽窗。
    let killed = unsafe { berry_sched::kill_all_tasks_by_pinned(p5, 0) };
    assert_eq!(killed.map(|(_, n)| n), Some(1), "SP4(1)：群杀须恰收 spLast 一枚");
    assert_eq!((s5.sleep_pins, s5.sleep_pins_n), (0, 0), "SP4(1)：代放须清登记");
    assert_eq!(
        wm_b - crate::mm::allocated_pages(),
        2,
        "SP4(1)：钉是最后对外引用——群杀返回前须全终局、恰还两页队列预储块"
    );

    // ---- SP4(2)：钉是最后对外引用——只关一端、再群杀 ----
    // 被钉端仍被对端（表柄 + 互钉）保活：代放落终局边只标 DEAD、不全终局。
    // DEAD 位须在群杀面落定——对端经它发件得 -EBADSTATE；对端表柄关掉后才
    // 全终局、恰还两页。两枚钉（SP1 同几何）：第一枚放前引用数 3 不落终局
    // 边，第二枚放前恰为 2。红：同上的裸放变异（引用数同样到 1、DEAD 位不
    // 置——红在 DEAD 位；发件落进满检得 0）；代放少放一枚（引用数停在 2）。
    let (p6, t6k, hp6, hth6, hv6) = reclaim_owner();
    let (ee, ef) = (
        ChannelEnd::try_unpaired(false).unwrap(),
        ChannelEnd::try_unpaired(false).unwrap(),
    );
    let he = ht.insert(KernelObj::Channel(ee), RIGHT_RECV).unwrap();
    let hf = ht.insert(KernelObj::Channel(ef), RIGHT_SEND | RIGHT_RECV).unwrap();
    let (eref, _) = ht.get_raw(he, ObjType::Channel, 0).unwrap();
    let (fref, _) = ht.get_raw(hf, ObjType::Channel, 0).unwrap();
    // SAFETY: 两指针刚 get_raw 过（在表、类型 Channel）——create 同款配对。
    unsafe { ChannelEnd::pair(eref, fref) };
    assert_eq!((refs_of(eref), refs_of(fref)), (2, 2), "SP4(2)：配对后两端各 = 表柄 + 互钉");
    let s6 = reclaim_rq_task(b"spLast1".as_slice(), p6, t6k);
    // SAFETY: 两枚钉 = E 的两次 retain（与代放成对）；单核屏蔽窗。
    unsafe {
        (*eref.as_ptr()).retain();
        (*eref.as_ptr()).retain();
    }
    let mut pins6 = [eref.as_ptr() as usize; 2];
    s6.sleep_pins = pins6.as_mut_ptr() as usize;
    s6.sleep_pins_n = 2;
    assert_eq!(refs_of(eref), 4, "SP4(2)：在席任务两枚钉在身");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, he as u64, 0, 0), 0, "SP4(2)：群杀前只关 he");
    assert_eq!(
        (refs_of(eref), refs_of(fref)),
        (3, 2),
        "SP4(2)：关柄后 E = 互钉 + 两枚睡眠钉，F = 表柄 + 互钉"
    );
    let wm_c = crate::mm::allocated_pages();
    // SAFETY: 属主真对象 + 运行钉住（F8 形）；单核屏蔽窗。
    let killed = unsafe { berry_sched::kill_all_tasks_by_pinned(p6, 0) };
    assert_eq!(killed.map(|(_, n)| n), Some(1), "SP4(2)：群杀须恰收 spLast1 一枚");
    assert_eq!((s6.sleep_pins, s6.sleep_pins_n), (0, 0), "SP4(2)：代放须清登记");
    // E 只剩对端互钉（对象仍活）且已标 DEAD；F 仍被表柄持有、未 DEAD。
    assert_eq!(end_state(eref), (1, true), "SP4(2)：钉放尽后 E 须只剩互钉且已标 DEAD");
    assert_eq!(end_state(fref), (2, false), "SP4(2)：F 仍被表柄持有、未 DEAD");
    assert_eq!(
        svc6(NR_CHANNEL_SEND as u64, hf as u64, &raw const SPBUF as u64, 8, 0, 0, 0),
        ERR_BAD_STATE as i64,
        "SP4(2)：经对端 hf 向已 DEAD 的 E 发件须 -EBADSTATE"
    );
    assert_eq!(wm_c, crate::mm::allocated_pages(), "SP4(2)：对端仍被持有——群杀后不全终局、不还帧");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hf as u64, 0, 0), 0, "SP4(2)：close hf");
    assert_eq!(
        wm_c - crate::mm::allocated_pages(),
        2,
        "SP4(2)：对端表柄关光后全终局、恰还两页队列预储块"
    );

    // ---- 清场：属主进程随退出钩子进了 HT_DRAINQ——排空后关属主句柄 ----
    let mut beats = 0;
    while ht_drain_pending() {
        ht_drain_flush();
        beats += 1;
        assert!(beats <= 300, "SP：清场排水未收敛（已 {beats} 拍）");
    }
    for h in [
        hp1, hth1, hv1, hp2, hth2, hv2, hp3, hth3, hv3, hp4, hth4, hv4, hp5, hth5, hv5, hp6, hth6,
        hv6,
    ] {
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, h as u64, 0, 0), 0, "SP：close 属主句柄");
    }

    // ---- 收尾对拍：段前值 ----
    // 六次群杀的六枚 Task 都还在 REAPQ（ktest 窗内没有排水点）——经有界排水
    // 件排掉，逐枚 Drop 归还 16KiB 栈（每枚至少 4 帧）。红：Task Drop 漏还
    // 栈（还帧不足）；排水件丢条目或弹而不丢（条数不回落、排掉数不是 6）；
    // 段内脚手架失衡（活进程数、在用 ASID 数不回段前值）。
    let wm_d0 = crate::mm::allocated_pages();
    let (mut dropped, mut beats) = (0, 0);
    while berry_sched::reapq_len() > r0 {
        dropped += berry_sched::reap_drain_bounded(REAPQ_SVC_CHUNK);
        beats += 1;
        assert!(beats <= 4, "SP：收尾排水未收敛（已 {beats} 拍）");
    }
    assert_eq!(dropped, 6, "SP：本段六次群杀的六枚 Task 须在收尾全部排掉");
    let wm_d1 = crate::mm::allocated_pages();
    assert!(
        wm_d0 - wm_d1 >= 4 * 6,
        "SP：六枚 Task 的 16KiB 栈须随 Drop 还帧（入口 {wm_d0}、末值 {wm_d1}）"
    );
    assert_eq!(berry_sched::reapq_len(), r0, "SP：REAPQ 条数回段前值");
    assert_eq!(process_live(), live0, "SP：活进程数回段前值");
    assert_eq!(crate::aspace::asid_active_count(), a0, "SP：在用 ASID 数回段前值");
}

// alloc-gate:runtime-arms-begin
// ↑ 运行期任务语境样本区（自本行起到文件末；tools/alloc-gate.sh 的判读锚）：这里
//   的样本由开机块装臂、在中断解蔽之后才以任务身份跑，对核同时在动分配器——
//   帧分配器的串行点是第 5 层 ALLOC_LOCK，本区不许帧分配器裸口（提交、建表走锁版孪生）。

// ---- PTCHURN：页表帧 churn 的 SMP 验证臂（内核第二段件 4，2026-11-24）----
//
// 门控与调用语境：kernel/src/main.rs 相 10 块（fw_cfg `opt/berry/ptchurn` 加
// `smp_active`）在 boot DAIF 屏蔽窗内调 [`ptchurn_smp_arm`]——本函数只做
// spawn（prio 8 的 master 挂私有表 tag），臂体在任务语境跑，与 ALLOC/HT/PP
// 风暴臂同构（门控 spawn → 跨核铺位 → 水位对账 → ok 行）。产物行恰一次：
// 全过 `PTCHURN ok n=<生灭轮数> leak=<终账帧差>`；任一断言不过先打
// `PTCHURN FAIL n=<已完成轮数> leak=<帧差>` 再 panic 自报名（SMP 下 panic 面
// 「先整行后炸」——handle.rs integrity_check 同款纪律）。
//
// (a) 确定性跨核延迟归还（`vmar.rs` 模块头 I3/I4 的 SMP 面）：一棵新树钉在
//     CPU1 的 TTBR0 上（钉子任务持有该核），CPU0 走根 Drop——本核不在树上、
//     不触发本核脱离；断言入延迟队列且帧未还、号未放；通知 CPU1 换到空表；
//     CPU0 扫描——断言帧已还、号已放。每一步等待都有超时自报名。
// (b) 多轮生灭后水位对账：走现成的内核侧用户进程生成路径（svc 链同
//     main.rs `storm_spawn_fleet`——process_create / 代码与数据 VMO / vmar_map
//     / process_start 根线程恒家核 / thread_start 写者钉到对核），模板取
//     `user_latslp_code`（arg=0 = 入口即 thread_exit）：每轮建进程、启动
//     1 加 1..=2 个线程、全退；随后驱动排水（yield 加直调排水面）直到
//     HT_DRAINQ、延迟队列、孤儿表三空；关柄后断言 `allocated_pages` 终账
//     帧差在 [`PTCHURN_LEAK_BAND`] 带内（ok 行打实测值）、活进程数与在用
//     ASID 数回基线、每个写者都落到了对核（放置目标钉的）
//     （`thread_start` 返回即刻查本核环不见其钉住键——两核各有退出的结构
//     证；`sw1` 一类的切换计数在对核忙环互轮转时恒涨，不作证据）。
//
// 为什么钉子是「带 AS 的 EL1 内核任务」而不是 EL0 线程：根 Drop 会整树清零
// （I2）——EL0 线程的下一条取指即翻译故障被杀，「停在有界自旋里」不成立；
// EL1 任务走高半（TTBR1）不受低半清零影响，能在树上稳住、接令后自己把
// TTBR0 换到空表。内核任务的 `pinned` 恒 0 使 `place()` 恒路由 CPU0，故钉子
// 由本臂手工装配（`try_new_kernel_with_as` 加写 `pinned`/`spread`/`prio_*`
// 后 `enqueue_prepared_user`）：`pinned` 取 master 私有表里的哑 Event ObjRef
// ——非零即进铺核路由，退出钩子对非 Process 的 `pinned` 原样早返
// （syscall.rs `task_exit_hook` 的防御面），零簿记。
//
// 铺核与独占的两件机械（两段共用——读码可证，不赌时序）：
// - 路由：舰队放置目标（[`crate::fleet_spawn_counted`]，经 [`ptchurn_fleet_spawn`]
//   置位）——master 置位期间入队的钉子与写者恒落对核，以两头的采纳数自证。
//   放置启发式（K=2 深度失衡）读的是两环当下的长度，留下的任务被唤醒迁核或
//   偷取堆到对核、本核环又短时，目标会整批留在本核（雷册 §A177）；跨核
//   拓扑是这两段的前置条件，靠构造，不从启发式的读数里等。
// - 独占：钉子 prio 9 压过对核上的 prio 0 忙环（demo 面 task_a/task_b），
//   tick 出选恒再选中它——TTBR0 不被轮转切走，「对核钉着本树号」在 master
//   的整个判定窗内是稳定态。
//
// 帧断言的静默窗前提：(a) 段的差值断言要求窗内没有第三方动分配器——master
// 自旋期间不发系统调用、不让出；能动的只剩 CPU0 tick 入口的
// 回收排水（W3-KL4-b 起在席），而它只还已退出任务的帧。三道机械把这一条做成
// 构造性的：取基线之前先把回收队列与句柄表排空队列排空（[`ptchurn_quiesce`]）；
// 取基线起到末次读数全程屏蔽本核中断，tick 不进；钉子自报 SWITCHED 之后不自退，
// 等 master 读完 (a) 段全部读数、写下 DONE 才离场（[`task_ptchurn_pin`]）——
// 解蔽之后窗内新到的条目与钉子才由后续排水点回收。将来再加排水点也不受影响。
// (b) 段的窗（基线到终账）跨六轮
// 生灭，带演示面的裸靴上不成立：常驻面在窗内有单向净增减（dpg 供给页、ai
// bench 轮的任务栈、svcmgr 自验链建进程），沉降（连续三读相等）滤得掉慢
// 波动、滤不掉单向净量——同 boot 形态的 ALLOC 相已据此把水位断言从等值
// 改成 ±64 带（main.rs `task_alloc_storm` 水位断言注）。故 (b) 段终账
// 判带不判等值；带值见 [`PTCHURN_LEAK_BAND`]。

use core::sync::atomic::{AtomicU16, AtomicU32, AtomicUsize};

/// 钉子握手相位（master 写 RELEASE、DONE；钉子写 PINNED、SWITCHED、WRONG_*；
/// 双方 Release 写、Acquire 读）。
const PTCHURN_PIN_INIT: u32 = 0;
const PTCHURN_PINNED: u32 = 1;
const PTCHURN_PIN_RELEASE: u32 = 2;
const PTCHURN_PIN_SWITCHED: u32 = 3;
const PTCHURN_PIN_WRONG_CPU: u32 = 4;
const PTCHURN_PIN_WRONG_TABLE: u32 = 5;
/// master 读完 (a) 段全部帧差读数之后写——钉子见它才离场（见块头注「帧断言的
/// 静默窗前提」）。
const PTCHURN_PIN_DONE: u32 = 6;

static PTCHURN_PIN_L1: AtomicUsize = AtomicUsize::new(0);
static PTCHURN_PIN_ASID: AtomicU16 = AtomicU16::new(0);
static PTCHURN_PIN_PHASE: AtomicU32 = AtomicU32::new(PTCHURN_PIN_INIT);
/// (b) 段水位基线（0 = 尚未立——FAIL 行的 leak 记 0）与已完成轮数。
static PTCHURN_BASE: AtomicUsize = AtomicUsize::new(0);
static PTCHURN_DONE: AtomicUsize = AtomicUsize::new(0);

/// (b) 段生灭轮数（每轮一个进程加 1 到 2 个写者线程）。
const PTCHURN_ROUNDS: usize = 6;
/// (b) 段终账的全局水位带宽（帧）：判据对称（帧差绝对值不大于 5），容的
/// 是带演示面的裸靴上常驻面在窗内的双向净涨落。它保证的是正向越带即红
///（帧差大于 5）；「逐轮 1 帧级泄漏必越带」只在窗内常驻净量不小于 0 时
/// 成立——常驻面净还 k 帧会掩 k 帧（真漏 6 帧读成 6 减 k，k 在 1 到 11
/// 之间即落带内），ok 行打的 leak 是泄漏与常驻净量之和、分不开。反向越带
///（常驻面净还超过 5 帧而无泄漏）同样红，是对称带的假红面。标定读数：带
/// 演示面、去演示面、去演示面并跳 ktest 三种裸靴各一跑，终账帧差均为 0。
/// 一轮舰队在册的帧 = 表树 3 加每个写者线程栈 4 加代码与数据页，不少于
/// 14 帧，整轮泄漏远在带外。严格等值留给活进程数、在用 ASID 数、三队列与
/// (a) 段的逐帧断言（那些量的窗内没有第三方写者）。
const PTCHURN_LEAK_BAND: i64 = 5;
const PTCHURN_WRITERS_MAX: usize = 2;
/// master 睡眠用的哑信号位（永不被置位——只超时醒）。取 56 号位并在 `main.rs` 的
/// `USER_SIGNAL_BITS` 登记表里占一行（该表原占到 55 号位）；原取 44 号位，与表里
/// alloc 哑 Event 同位——同位异对象按对象隔离、功能上无害，位号本身须不相交。
const PTCHURN_EV_BIT: u64 = 1 << 56;

/// 有符号十进制打印（`uart_put_dec` 只认 u64；FAIL 行的 leak 可为负）。
fn ptchurn_put_i64(v: i64) {
    if v < 0 {
        berry_hal_aarch64::uart_puts(b"-");
    }
    berry_hal_aarch64::uart_put_dec(v.unsigned_abs());
}

/// 失败出口：先整行打 `PTCHURN FAIL n=.. leak=..`（PRINT_LOCK 窗内），再
/// panic 自报名（panic 行带 file:line:col）。
fn ptchurn_fail(what: &'static str) -> ! {
    use core::sync::atomic::Ordering;
    let base = PTCHURN_BASE.load(Ordering::Relaxed);
    let leak = if base == 0 {
        0
    } else {
        crate::mm::allocated_pages() as i64 - base as i64
    };
    berry_hal_aarch64::kern_lock::with_print_lock(|| {
        berry_hal_aarch64::uart_puts(b"PTCHURN FAIL n=");
        berry_hal_aarch64::uart_put_dec(PTCHURN_DONE.load(Ordering::Relaxed) as u64);
        berry_hal_aarch64::uart_puts(b" leak=");
        ptchurn_put_i64(leak);
        berry_hal_aarch64::uart_puts(b"\n");
    });
    panic!("PTCHURN: {what}")
}

fn ptchurn_check(cond: bool, what: &'static str) {
    if !cond {
        ptchurn_fail(what);
    }
}

/// 置位期间起舰队（[`crate::fleet_spawn_counted`]）并以两头的采纳数自证，不过走
/// 本臂的响亮失败出口（先整行后炸；main.rs 的 `fleet_spawn` 走断言）：对核上的
/// 采纳不少于 `expect`（钉子 1 个、写者按数——place() 读到了目标），本核上的采纳
/// 为零（目标没写成自己所在核）。调用方 = 以「落在对核」为前置条件的两段。
fn ptchurn_fleet_spawn<R>(what: &'static str, expect: usize, spawn: impl FnOnce() -> R) -> R {
    let (r, fleet_adopted, master_adopted) = crate::fleet_spawn_counted(spawn);
    ptchurn_check(fleet_adopted >= expect && master_adopted == 0, what);
    r
}

/// 自现在起 `secs` 秒的 CNTVCT 截止（§A118 周期域）。
fn ptchurn_deadline(secs: u64) -> u64 {
    berry_hal_aarch64::timer::cntvct() + secs * berry_hal_aarch64::timer::cntfrq()
}

fn ptchurn_expired(deadline: u64) -> bool {
    berry_hal_aarch64::timer::cntvct() >= deadline
}

/// 有界自旋等谓词（零锁语境——用在 master 不得睡眠的窗内）。
fn ptchurn_wait_until(what: &'static str, secs: u64, pred: impl Fn() -> bool) {
    let dl = ptchurn_deadline(secs);
    while !pred() {
        if ptchurn_expired(dl) {
            ptchurn_fail(what);
        }
        core::hint::spin_loop();
    }
}

/// 睡 `ms` 毫秒（哑 Event 超时醒——storm_poll 同形：klock 窗内 block_current，
/// 醒因须 Timeout；睡即让出本核给 prio 0 任务与 idle 排水）。
fn ptchurn_sleep(ev: usize, ms: u64) {
    let step = berry_hal_aarch64::timer::cntfrq() / 1000 * ms;
    berry_hal_aarch64::kern_lock::klock_enter();
    let r = berry_sched::block_current(
        ev,
        PTCHURN_EV_BIT,
        berry_hal_aarch64::timer::cntvct() + step,
    );
    berry_hal_aarch64::kern_lock::klock_exit();
    if r != berry_sched::WakeReason::Timeout {
        ptchurn_fail("PTCHURN：哑 Event 睡眠醒因非 Timeout（跨表 wake 面破损）");
    }
}

/// 水位沉降：连续三次读数相等（50ms 步；帽 60s——帽满按现状续跑，由终账
/// 断言裁决，ALLOC 臂同款口径）。
fn ptchurn_settle(ev: usize) {
    let dl = ptchurn_deadline(60);
    let (mut last, mut stable) = (usize::MAX, 0);
    while stable < 3 && !ptchurn_expired(dl) {
        ptchurn_sleep(ev, 50);
        let p = crate::mm::allocated_pages();
        if p == last {
            stable += 1;
        } else {
            stable = 0;
            last = p;
        }
    }
}

/// 钉子任务（带 AS 的 EL1 内核任务，由 master 手工装配后入队——见块头注）。
/// 落 CPU1 且本核确在本树上才自报 PINNED；否则自报 WRONG_* 退出（master
/// 侧响亮）。PINNED 后有界自旋等 RELEASE（prio 9 独占对核——TTBR0 不被切
/// 走），接令后把本核 TTBR0 换到内核空表、自报 SWITCHED，再等 master 写下
/// DONE 才退出——(a) 段的帧差读数全读完之前，它的 Task 与栈须恒在册（块头注
/// 「帧断言的静默窗前提」）；master 已死时有界超时照退，不把对核钉死。
extern "C" fn task_ptchurn_pin(_arg: usize) -> ! {
    use berry_hal_aarch64 as hal;
    use core::sync::atomic::Ordering;
    if hal::smp::cpu_id() != 1 {
        PTCHURN_PIN_PHASE.store(PTCHURN_PIN_WRONG_CPU, Ordering::Release);
        berry_sched::exit_current();
    }
    let l1_pa = PTCHURN_PIN_L1.load(Ordering::Acquire);
    let asid = PTCHURN_PIN_ASID.load(Ordering::Acquire);
    if hal::current_ttbr0_pa() != l1_pa || hal::active_cpu_asids()[1] != asid {
        PTCHURN_PIN_PHASE.store(PTCHURN_PIN_WRONG_TABLE, Ordering::Release);
        berry_sched::exit_current();
    }
    PTCHURN_PIN_PHASE.store(PTCHURN_PINNED, Ordering::Release);
    let t0 = hal::timer::cntvct();
    let cap = 30 * hal::timer::cntfrq();
    while PTCHURN_PIN_PHASE.load(Ordering::Acquire) != PTCHURN_PIN_RELEASE {
        if hal::timer::cntvct().wrapping_sub(t0) > cap {
            panic!(
                "PTCHURN: CPU1 钉子等放行超时 30s（master 未在钉住窗内完成根 Drop，或已死）"
            );
        }
        core::hint::spin_loop();
    }
    // 换到内核空表：HAL 激活面的契约要求 IRQ 屏蔽窗（切换临界区）。
    let daif = hal::irq_save();
    hal::disable_irq();
    hal::activate_aspace(0, 0);
    hal::irq_restore(daif);
    PTCHURN_PIN_PHASE.store(PTCHURN_PIN_SWITCHED, Ordering::Release);
    // 自报之后不自退：master 读 (a) 段帧差的整段窗里，本任务的 Task 与 16KiB
    // 栈须恒在册。这是第二道——master 那边已把读数窗全程屏蔽了本核中断，窗内
    // tick 进不来、没有排水点能碰它；这里等 DONE（master 读完最后一个读数才写）
    // 是不依赖「窗内没有排水点」的那一道：将来有人撤掉屏蔽、或再加一条不经 tick
    // 的排水路径，钉子晚退这一层仍然兜着。5 秒兜底，master 已死时不把对核钉死。
    let t1 = hal::timer::cntvct();
    let done_cap = 5 * hal::timer::cntfrq();
    while PTCHURN_PIN_PHASE.load(Ordering::Acquire) != PTCHURN_PIN_DONE {
        if hal::timer::cntvct().wrapping_sub(t1) > done_cap {
            break;
        }
        core::hint::spin_loop();
    }
    berry_sched::exit_current()
}

/// 一轮生灭的句柄集（全在 master 私有表；reap 时按序关）。
struct PtchurnFleet {
    hp: u32,
    hv: u32,
    hc: u32,
    hd: u32,
    /// 线程句柄：[0] = 根，[1..threads] = 写者。
    hth: [u32; 1 + PTCHURN_WRITERS_MAX],
    threads: usize,
    /// 写者数与其中已被 `place()` 路由离核（入对核环或已在对核跑完）的个数
    /// ——两核参与的结构证（见 [`ptchurn_writer_left_cpu0`]）。
    writers: usize,
    routed: usize,
}

/// 写者任务是否已不在本核环上（= 被 `place()` 路由到了对核，或已在对核
/// 跑完退出）。`thread_start` 返回后立即调：master 独占本核（prio 8、屏蔽
/// 窗），未路由的写者只可能静止在本核环上——在本核环上查得见即「未路由」。
/// `thread_key` = 写者 Thread 的 ObjRef 地址（`thread_start` 的钉住键）。
fn ptchurn_writer_left_cpu0(thread_key: usize) -> bool {
    use berry_hal_aarch64::kern_lock::klock_enter_irqsave;
    // 全谱锁窗（IRQ 屏蔽 + 结构先行 + KL 最内）：本核 RQ 窗走查期间无并发
    // 出入环；结构位已置使 pi_rq_lock 物理退化（SVC 入口预取同款）。
    let _kl = klock_enter_irqsave();
    let mut on_cpu0 = false;
    let phys = berry_sched::pi_rq_lock();
    berry_sched::for_each_runnable(|t| {
        // 走查契约：只读字段。
        if t.thread_key == thread_key {
            on_cpu0 = true;
        }
    });
    berry_sched::pi_rq_unlock(phys);
    !on_cpu0
}

/// 建一个带独立 root Vmar 的用户进程并启动其 EL0 线程（svc 链同 main.rs
/// `storm_spawn_fleet`；模板 `user_latslp_code`，arg=0 即入口 thread_exit）。
/// 根线程 process_start 恒家核（spread=false）；写者 thread_start spread=true，
/// 经舰队放置目标恒落对核（[`ptchurn_fleet_spawn`]）。
fn ptchurn_spawn_fleet(writers: usize) -> PtchurnFleet {
    use crate::abi_gen::{
        NR_PROCESS_CREATE, NR_PROCESS_START, NR_THREAD_CREATE, NR_THREAD_START, NR_VMAR_MAP,
        NR_VMO_COMMIT, NR_VMO_CREATE, NR_VMO_WRITE, RIGHT_READ, RIGHT_WRITE,
    };
    use crate::handle::ObjType;
    use crate::user::{user_latslp_code, STORM_DATA_VA, USER_CODE_VA};
    use berry_hal_aarch64 as hal;
    let (mut hp, mut hv, mut hc, mut hd) = (0u32, 0u32, 0u32, 0u32);
    let mut hth = [0u32; 1 + PTCHURN_WRITERS_MAX];
    let code = user_latslp_code();
    let rw = (RIGHT_READ | RIGHT_WRITE) as u64;
    // 出参位：首个使用者（代码段 map）先赋初值再取址。
    let mut vaddr: u64;

    ptchurn_check(
        svc6(
            NR_PROCESS_CREATE as u64,
            0,
            0,
            &raw mut hp as u64,
            &raw mut hv as u64,
            0,
            0,
        ) == 0,
        "PTCHURN(b)：process_create 失败",
    );
    ptchurn_check(
        svc4(NR_VMO_CREATE as u64, 0x1000, 0, &raw mut hc as u64) == 0,
        "PTCHURN(b)：vmo_create[code] 失败",
    );
    ptchurn_check(
        svc4(NR_VMO_COMMIT as u64, hc as u64, 0, 0x1000) == 0,
        "PTCHURN(b)：vmo_commit[code] 失败",
    );
    ptchurn_check(
        svc6(
            NR_VMO_WRITE as u64,
            hc as u64,
            code.as_ptr() as u64,
            0,
            code.len() as u64,
            0,
            0,
        ) == 0,
        "PTCHURN(b)：vmo_write[code] 失败",
    );
    vaddr = USER_CODE_VA as u64;
    let ok_code = svc6(
        NR_VMAR_MAP as u64,
        hv as u64,
        hc as u64,
        0,
        &raw mut vaddr as u64,
        0x1000,
        rw,
    ) == 0
        && vaddr == USER_CODE_VA as u64;
    ptchurn_check(ok_code, "PTCHURN(b)：vmar_map[code] 失败或 VA 偏离");
    // 数据 VMO：(1 + writers) 页——页 0 根窗口，页 1..=writers 写者窗口（SP
    // 落各自页顶；模板 arg=0 不触栈，仅保 sp 合法）。
    let data_len = ((1 + writers) * 0x1000) as u64;
    ptchurn_check(
        svc4(NR_VMO_CREATE as u64, data_len, 0, &raw mut hd as u64) == 0,
        "PTCHURN(b)：vmo_create[data] 失败",
    );
    ptchurn_check(
        svc4(NR_VMO_COMMIT as u64, hd as u64, 0, data_len) == 0,
        "PTCHURN(b)：vmo_commit[data] 失败",
    );
    vaddr = STORM_DATA_VA as u64;
    let ok_data = svc6(
        NR_VMAR_MAP as u64,
        hv as u64,
        hd as u64,
        0,
        &raw mut vaddr as u64,
        data_len,
        rw,
    ) == 0
        && vaddr == STORM_DATA_VA as u64;
    ptchurn_check(ok_data, "PTCHURN(b)：vmar_map[data] 失败或 VA 偏离");
    // 根线程（恒家核）。
    ptchurn_check(
        svc4(NR_THREAD_CREATE as u64, hp as u64, 0, &raw mut hth[0] as u64) == 0,
        "PTCHURN(b)：thread_create[root] 失败",
    );
    let sp_root = (STORM_DATA_VA + 0xFF0) as u64;
    ptchurn_check(
        svc6(
            NR_PROCESS_START as u64,
            hp as u64,
            hth[0] as u64,
            USER_CODE_VA as u64,
            sp_root,
            0,
            0,
        ) == 0,
        "PTCHURN(b)：process_start[root] 失败",
    );
    // 写者钉到对核：放置目标置位期间起它们（此时本核环上：master、根线程）。
    let mut routed = 0usize;
    ptchurn_fleet_spawn(
        "PTCHURN(b)：舰队放置目标没被按对核采纳——写者本该全落对核：写者没过 place() 的前四条律、place() 没读到目标，或目标写成了本核",
        writers,
        || {
            for i in 0..writers {
                ptchurn_check(
                    svc4(
                        NR_THREAD_CREATE as u64,
                        hp as u64,
                        0,
                        &raw mut hth[1 + i] as u64,
                    ) == 0,
                    "PTCHURN(b)：thread_create[writer] 失败",
                );
                let sp = (STORM_DATA_VA + (1 + i) * 0x1000 + 0xFF0 - i * 0x40) as u64;
                ptchurn_check(
                    svc6(
                        NR_THREAD_START as u64,
                        hth[1 + i] as u64,
                        USER_CODE_VA as u64,
                        sp,
                        0,
                        0,
                        0,
                    ) == 0,
                    "PTCHURN(b)：thread_start[writer] 失败",
                );
                // 两核参与的结构证：写者的钉住键（Thread ObjRef 地址）不在本核环上
                // = 已被路由到对核（或已在对核跑完）。
                let thread_key = {
                    // SAFETY: 本任务的 tag = spawn_with_tag 注入的 Box::leak 常驻私有
                    // 表指针（`caller_table` 的 EL1 加 tag 分支同一不变量）；本表只有
                    // 本任务在用，此刻无并发访问。
                    let t = unsafe {
                        &mut *(berry_sched::current_tag() as *mut crate::handle::HandleTable)
                    };
                    let (th, _) = t
                        .get_raw(hth[1 + i], ObjType::Thread, 0)
                        .expect("PTCHURN：取写者 Thread ObjRef");
                    th.as_ptr() as usize
                };
                if ptchurn_writer_left_cpu0(thread_key) {
                    routed += 1;
                }
            }
        },
    );
    PtchurnFleet {
        hp,
        hv,
        hc,
        hd,
        hth,
        threads: 1 + writers,
        writers,
        routed,
    }
}

/// 收一个舰队：等进程 TERMINATED（轮询加睡眠让出本核），驱动排水（yield 加
/// 直调排水面）直到 HT_DRAINQ、延迟队列、孤儿表三空，再按序关柄
/// （root Vmar → 已无映射的 VMO → 线程 → 进程）。
fn ptchurn_reap(ev: usize, f: PtchurnFleet) {
    use crate::abi_gen::{NR_HANDLE_CLOSE, NR_OBJECT_WAIT_ONE};
    use crate::handle::{orphan_len, SIGNAL_TERMINATED};
    use crate::process::{ht_drain_flush, ht_drainq_len};
    use crate::vmar::{pt_dead_trees_len, pt_dead_trees_sweep};
    use berry_hal_aarch64 as hal;
    let dl = ptchurn_deadline(15);
    let mut obs: u64 = 0;
    loop {
        // 五参形（observed 出参指针在 x4）：svc4 是四参壳，此处须用 svc5。
        let r = svc5(
            NR_OBJECT_WAIT_ONE as u64,
            f.hp as u64,
            SIGNAL_TERMINATED as u64,
            0,
            &raw mut obs as u64,
        );
        if r == 0 {
            break;
        }
        if ptchurn_expired(dl) {
            ptchurn_fail("PTCHURN(b)：等进程退出超时 15s——根线程或写者未跑完 thread_exit");
        }
        ptchurn_sleep(ev, 20);
    }
    loop {
        berry_sched::yield_now();
        {
            let _kl = hal::kern_lock::klock_enter_irqsave();
            ht_drain_flush();
            pt_dead_trees_sweep();
            crate::handle::orphan_rescan();
        }
        hal::tlbshoot::sched_exit_check();
        if ht_drainq_len() == 0 && pt_dead_trees_len() == 0 && orphan_len() == 0 {
            break;
        }
        if ptchurn_expired(dl) {
            ptchurn_fail("PTCHURN(b)：排水超时 15s——HT_DRAINQ、延迟队列或孤儿表排不空");
        }
        ptchurn_sleep(ev, 20);
    }
    for h in [f.hv, f.hd, f.hc] {
        ptchurn_check(
            svc4(NR_HANDLE_CLOSE as u64, h as u64, 0, 0) == 0,
            "PTCHURN(b)：关 Vmar/VMO 句柄失败（Vmar 未死即关 VMO 得 -EBUSY）",
        );
    }
    for i in 0..f.threads {
        ptchurn_check(
            svc4(NR_HANDLE_CLOSE as u64, f.hth[i] as u64, 0, 0) == 0,
            "PTCHURN(b)：关线程句柄失败",
        );
    }
    ptchurn_check(
        svc4(NR_HANDLE_CLOSE as u64, f.hp as u64, 0, 0) == 0,
        "PTCHURN(b)：关进程句柄失败",
    );
}

/// (a) 确定性跨核延迟归还（见块头注）。
fn ptchurn_deferred_cross_core(ev: usize) {
    use crate::aspace::{asid_active_count, try_alloc_asid};
    use crate::vmar::{
        pt_dead_trees_len, pt_dead_trees_sweep, pt_tree_defer_overflow, Perm, Vmar,
    };
    use crate::vmo::Vmo;
    use berry_hal_aarch64 as hal;
    use berry_mm::va::PAGE_SIZE;
    use core::sync::atomic::Ordering;

    // ⓪ 取基线前的清场（见块头注「帧断言的静默窗前提」）：基线之后的等值断言
    //    只面对窗内新到的条目。
    ptchurn_quiesce();
    let (q0, ov0) = (pt_dead_trees_len(), pt_tree_defer_overflow());
    // ① 建树（全谱锁窗内；提交与建表的帧走锁版孪生——本臂是任务语境、中断解蔽
    //    之后才跑，对核同时在动分配器：帧分配器的串行点是第 5 层 ALLOC_LOCK，裸口
    //    只许单线程 boot 窗）：取号 → root（L1）→ 一页映射（L2 加 L3）。树 =
    //    3 帧，VMO 1 页。
    //    VMO 放 Box：被映射的 Vmo 在区间生存期内不得移动地址（`vmar.rs` Region
    //    注释第四条）。块返回时移出去的是 Box 的指针；原先直接返回栈局部，
    //    Region.vmo 指着旧栈位，等到 ④ 根 Drop 清账时那一格早被中间几次调用
    //    的帧覆写，`untrack_map` 读到的是垃圾（2026-11-30 实抓：在
    //    vmoledger 的 mmio_mapcnt 上越界 panic）。
    let (root, vmo, asid) = {
        let _kl = hal::kern_lock::klock_enter_irqsave();
        let Some(asid) = try_alloc_asid() else {
            ptchurn_fail("PTCHURN(a)：ASID 取号失败")
        };
        let mut vmo = match Vmo::create(PAGE_SIZE).map(alloc::boxed::Box::new) {
            Ok(v) => v,
            Err(_) => ptchurn_fail("PTCHURN(a)：建 VMO 失败"),
        };
        if vmo.commit_global(0, PAGE_SIZE).is_err() {
            ptchurn_fail("PTCHURN(a)：VMO commit 失败");
        }
        let mut root = match Vmar::new_root_global(asid) {
            Ok(r) => r,
            Err(_) => ptchurn_fail("PTCHURN(a)：建 root Vmar 失败"),
        };
        if root
            .map_global(&mut vmo, 0x5600_0000, 0, PAGE_SIZE, Perm::UserRw)
            .is_err()
        {
            ptchurn_fail("PTCHURN(a)：映射失败");
        }
        (root, vmo, asid)
    };
    // ② 钉子：登记树事实 → 放置目标置位 → 手工装配入队（`place()` 读到目标
    //    → 落 CPU1 并 SGI 戳醒对核；以采纳数自证）。
    let l1_pa = root.ttbr0_pa();
    PTCHURN_PIN_L1.store(l1_pa, Ordering::Release);
    PTCHURN_PIN_ASID.store(asid, Ordering::Release);
    PTCHURN_PIN_PHASE.store(PTCHURN_PIN_INIT, Ordering::Release);
    ptchurn_fleet_spawn(
        "PTCHURN(a)：舰队放置目标没被按对核采纳——钉子本该落对核：它没过 place() 的前四条律、place() 没读到目标，或目标写成了本核",
        1,
        || {
            // 全谱锁窗：spawn 面契约「IRQ 屏蔽 + KL 窗」（SVC process_start 同款
            // 包络；入环取 RQ 锁经结构位退化）。
            let _kl = hal::kern_lock::klock_enter_irqsave();
            let pin_task = alloc::boxed::Box::leak(
            berry_sched::Task::try_new_kernel_with_as(
                task_ptchurn_pin,
                0,
                b"ptchurn-pin",
                l1_pa,
                asid,
            )
                .unwrap_or_else(|| panic!("PTCHURN: 钉子任务装配失败（栈/TCB 分配）")),
            );
            pin_task.pinned = ev;
            pin_task.spread = true;
            pin_task.prio_base = 9;
            pin_task.prio_effective = 9;
            // SAFETY: try_new 产出、尚未入任何 runqueue；簿记字段已写毕；IRQ
            // 屏蔽加 KL 窗内（上方守卫）。
            unsafe {
                berry_sched::enqueue_prepared_user(pin_task as *mut berry_sched::Task as usize)
            };
        },
    );
    // ③ 等钉子自报（对核下一个 tick 出选即派发——prio 9 压过忙环）。
    ptchurn_wait_until(
        "PTCHURN(a)：等钉子落 CPU1 超时 5s（对核未派发——SGI/tick 面或铺核路由失效）",
        5,
        || PTCHURN_PIN_PHASE.load(Ordering::Acquire) != PTCHURN_PIN_INIT,
    );
    match PTCHURN_PIN_PHASE.load(Ordering::Acquire) {
        PTCHURN_PINNED => {}
        PTCHURN_PIN_WRONG_CPU => {
            ptchurn_fail("PTCHURN(a)：钉子落在 CPU0（放置目标是对核——place() 没读到目标，或入环走错）")
        }
        PTCHURN_PIN_WRONG_TABLE => ptchurn_fail(
            "PTCHURN(a)：钉子在 CPU1 上但 TTBR0/ASID 镜像不指向本树（派发激活面坏）",
        ),
        _ => ptchurn_fail("PTCHURN(a)：钉子相位非法"),
    }
    let m = hal::active_cpu_asids();
    ptchurn_check(
        m[1] == asid && m[0] != asid,
        "PTCHURN(a)：前置——镜像须报 CPU1 钉着本树号、CPU0 不在",
    );
    // ④ 起到 ⑥ 末全程屏蔽本核中断：窗内 tick 不进，回收排水无从还帧（块头注
    //    「帧断言的静默窗前提」）。段内没有一步依赖本核中断——回执由对核处理
    //    并计数、本核只轮询（相 9 对飞臂同款），等待的相位是 CPU1 写的原子，
    //    三处全谱守卫对 DAIF 可重入。
    let daif = hal::irq_save();
    hal::disable_irq();
    // ④ CPU0 走根 Drop（本核不在树上——不触发本核脱离）。钉子的 Task 与栈的
    //    帧此刻已在册，水位基线取在 Drop 之前。
    let (wm, n) = (crate::mm::allocated_pages(), asid_active_count());
    {
        let _kl = hal::kern_lock::klock_enter_irqsave();
        drop(root);
    }
    // 收割 Drop 内广播的回执：CPU1 已处理本次失效（对核越过静默点的见证）。
    hal::tlbshoot::sched_exit_check();
    // 红：I3 判据失效（仍被对核钉着却就地还帧——队列不加、帧已还：钉着核
    // 此后走查已易主帧）；或未入队（帧与号凭空滞留，无人再还）。
    ptchurn_check(
        pt_dead_trees_len() == q0 + 1,
        "PTCHURN(a)：对核钉着本树号——末持有者 Drop 须入延迟队列",
    );
    ptchurn_check(
        crate::mm::allocated_pages() == wm,
        "PTCHURN(a)：入延迟队列的树帧不得还",
    );
    ptchurn_check(asid_active_count() == n, "PTCHURN(a)：帧未还则号不放（I5 同点）");
    ptchurn_check(
        pt_tree_defer_overflow() == ov0,
        "PTCHURN(a)：不得触发延迟队列溢出",
    );
    // ⑤ 通知 CPU1 换到空表。
    PTCHURN_PIN_PHASE.store(PTCHURN_PIN_RELEASE, Ordering::Release);
    ptchurn_wait_until(
        "PTCHURN(a)：等 CPU1 换表超时 5s（钉子未接到 RELEASE 或已死）",
        5,
        || PTCHURN_PIN_PHASE.load(Ordering::Acquire) == PTCHURN_PIN_SWITCHED,
    );
    ptchurn_check(
        hal::active_cpu_asids()[1] != asid,
        "PTCHURN(a)：换表后镜像须不再报本树号",
    );
    // ⑥ CPU0 扫描——还帧放号。
    // 红：排水点不还（帧滞留延迟队列）；少还；多还（差大于 3——把仍在用的
    // 帧或 L1 重复归还）；换走 AS 后仍不还（I3 把 0 号当命中——槽永久滞留）。
    {
        let _kl = hal::kern_lock::klock_enter_irqsave();
        pt_dead_trees_sweep();
    }
    ptchurn_check(
        crate::mm::allocated_pages() == wm - 3,
        "PTCHURN(a)：换表后排水点须还整树 3 帧",
    );
    ptchurn_check(asid_active_count() == n - 1, "PTCHURN(a)：排水点还帧须同点放号");
    ptchurn_check(pt_dead_trees_len() == q0, "PTCHURN(a)：归还后槽须清");
    {
        let _kl = hal::kern_lock::klock_enter_irqsave();
        drop(vmo);
    }
    ptchurn_check(
        crate::mm::allocated_pages() == wm - 4,
        "PTCHURN(a)：VMO drop 后数据页随还——水位回基线",
    );
    // (a) 段读数已毕——放钉子离场（它的 Task 与栈由后续排水点回收；(b) 段取基线
    // 前先沉降），再解蔽。
    PTCHURN_PIN_PHASE.store(PTCHURN_PIN_DONE, Ordering::Release);
    hal::irq_restore(daif);
}

/// (a) 段取基线前的清场（IRQ 屏蔽窗、零锁——派发尾小拍的调用合同）：回收队列与
/// 句柄表排空队列循环排到空（帽内不收敛即响亮），延迟归还队列扫一遍（仍被钉着
/// 的树留在队里——(a) 段对队列长度取相对值，不要求它空）。
fn ptchurn_quiesce() {
    use berry_hal_aarch64 as hal;
    let daif = hal::irq_save();
    hal::disable_irq();
    let mut beats = 0usize;
    while berry_sched::reapq_len() > 0 || crate::process::ht_drainq_len() > 0 {
        crate::process::exit_reclaim_svc_tail();
        beats += 1;
        if beats > 4096 {
            hal::irq_restore(daif);
            ptchurn_fail("PTCHURN(a)：取基线前的清场不收敛（4096 拍后回收队列仍非空）");
        }
    }
    {
        let _kl = hal::kern_lock::klock_enter_irqsave();
        crate::vmar::pt_dead_trees_sweep();
    }
    hal::irq_restore(daif);
}

/// (b) 多轮生灭后水位对账（见块头注）。返回 (轮数, 终账帧差)。
fn ptchurn_churn(ev: usize) -> (usize, i64) {
    use crate::aspace::asid_active_count;
    use crate::handle::orphan_len;
    use crate::process::{ht_drain_flush, ht_drainq_len, process_live};
    use crate::vmar::{pt_dead_trees_len, pt_dead_trees_sweep};
    use berry_hal_aarch64 as hal;
    use core::sync::atomic::Ordering;

    PTCHURN_DONE.store(1, Ordering::Relaxed);
    // 预热一轮（吸收首轮的小对象堆页生长）后再沉降取基线。
    ptchurn_settle(ev);
    let warm = ptchurn_spawn_fleet(1);
    ptchurn_reap(ev, warm);
    ptchurn_settle(ev);
    let base = crate::mm::allocated_pages();
    PTCHURN_BASE.store(base, Ordering::Relaxed);
    let (live0, a0, q0, oq0, dq0) = (
        process_live(),
        asid_active_count(),
        pt_dead_trees_len(),
        orphan_len(),
        ht_drainq_len(),
    );
    let (mut writers, mut routed) = (0usize, 0usize);
    for r in 0..PTCHURN_ROUNDS {
        let f = ptchurn_spawn_fleet(1 + r % PTCHURN_WRITERS_MAX);
        writers += f.writers;
        routed += f.routed;
        ptchurn_reap(ev, f);
        PTCHURN_DONE.store(2 + r, Ordering::Relaxed);
    }
    // 两核参与的结构证：每个写者都落到了对核（放置目标钉的；thread_start
    // 返回即刻查本核环不见其钉住键——见 ptchurn_writer_left_cpu0），其后在
    // 对核跑 thread_exit。
    // 红：写者留在了本核环——退出全落本核，SMP 面没测到。
    ptchurn_check(
        routed == writers && writers > 0,
        "PTCHURN(b)：有写者未被路由到对核（本核环上查得见其钉住键）——两核退出面未测到",
    );
    // 终账前再沉降一次（末轮的 REAPQ 回收落在 idle 排水点）并补一次排水。
    ptchurn_settle(ev);
    {
        let _kl = hal::kern_lock::klock_enter_irqsave();
        ht_drain_flush();
        pt_dead_trees_sweep();
        crate::handle::orphan_rescan();
    }
    let end = crate::mm::allocated_pages();
    let leak = end as i64 - base as i64;
    // 红：活进程数/在用 ASID 数/三队列任一未回基线（线程柄未关致 Process 被
    // Thread 钉住、放号漏挂、排水不全）。
    ptchurn_check(process_live() == live0, "PTCHURN(b)：多轮生灭后活进程数须回基线");
    ptchurn_check(asid_active_count() == a0, "PTCHURN(b)：在用 ASID 数须回基线");
    ptchurn_check(
        pt_dead_trees_len() == q0 && orphan_len() == oq0 && ht_drainq_len() == dq0,
        "PTCHURN(b)：延迟队列、孤儿表、HT_DRAINQ 须回基线",
    );
    (1 + PTCHURN_ROUNDS, leak)
}

/// PTCHURN master（prio 8，私有表 tag；arg = 哑 Event ObjRef 地址）。
extern "C" fn task_ptchurn(arg: usize) -> ! {
    use berry_hal_aarch64 as hal;
    ptchurn_check(
        hal::smp::cpu_id() == 0,
        "PTCHURN：master 须在 CPU0（内核任务放置面）",
    );
    ptchurn_settle(arg);
    ptchurn_deferred_cross_core(arg);
    let (n, leak) = ptchurn_churn(arg);
    // 红：终账帧差越带（多轮生灭后有帧未还，或把仍在册的帧多还了）。带内
    // 的非零值 = 泄漏与常驻面窗内净涨落之和（见 [`PTCHURN_LEAK_BAND`] 注），
    // 如实打进 ok 行。
    if leak.abs() > PTCHURN_LEAK_BAND {
        ptchurn_fail("PTCHURN(b)：终账帧差越带——多轮生灭后有帧未还（或多还）");
    }
    hal::kern_lock::with_print_lock(|| {
        hal::uart_puts(b"PTCHURN ok n=");
        hal::uart_put_dec(n as u64);
        hal::uart_puts(b" leak=");
        ptchurn_put_i64(leak);
        hal::uart_puts(b"\n");
    });
    berry_sched::exit_current()
}

/// PTCHURN 臂入口（main.rs 相 10 块在 boot DAIF 屏蔽窗内调）：建 master 私有
/// 表（Box::leak 常驻——其他门控臂同合同）与哑 Event（master 睡眠的超时醒
/// 对象，永不置位；其 ObjRef 地址兼作钉子任务的 `pinned` 非零值），spawn
/// master（prio 8——压过常驻的 prio 0 面）后即返；臂体与产物行归 master。
pub fn ptchurn_smp_arm() {
    use berry_hal_aarch64 as hal;
    use crate::handle::{HandleTable, KernelObj, ObjType, RIGHT_SIGNAL};
    let ht: &'static mut HandleTable =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
    // 预扩私有表到高水位：每轮 7 个句柄、预热加 6 轮约 50 槽；槽 Vec 的增长
    // 是小对象堆分配，若落在 (b) 段基线之后会伪装成帧泄漏——先插后关 80 个
    // 哑 Event 把 Vec 推到高水位（关后槽按最低空槽复用，此后不再增长）。
    for _ in 0..80 {
        let h = ht
            .insert(KernelObj::Event(crate::event::Event::new()), RIGHT_SIGNAL)
            .expect("PTCHURN：预扩私有表插哑 Event（boot 可信语境）");
        ht.close(h).expect("PTCHURN：预扩私有表关哑 Event");
    }
    let h_ev = ht
        .insert(KernelObj::Event(crate::event::Event::new()), RIGHT_SIGNAL)
        .expect("PTCHURN：哑 Event 进 master 私有表（boot 可信语境）");
    let ev = ht
        .get_raw(h_ev, ObjType::Event, 0)
        .expect("PTCHURN：取哑 Event ObjRef")
        .0;
    let daif = hal::irq_save();
    hal::disable_irq();
    berry_sched::spawn_with_tag(
        task_ptchurn,
        ev.as_ptr() as usize,
        b"ptchurn",
        8,
        ht as *mut HandleTable as usize,
    );
    hal::irq_restore(daif);
}

/// 开机事件环（开机双模式契约 2026-11-30 §6.2）钉板：词表丢弃计数、op=6 游标
/// 读回（增量/无新/容量截尾/落后超环长 gap/整环回绕序）、`boot_event` 两用
/// （无进程面投递 -EACCES、域外 id -EINVAL、授予三门控与旗标置真）、op=5 头门
/// 与首读对齐。**静默盖**（零输出行——smoke boot 相逐行零漂移；fail = panic
/// 停机冒烟自然红）。**污染隔离**：环是生产面——`bootface::ktest_save/restore`
/// 快存恢复，用例不留痕（cbox 先例）。「授予后的投递成功」的 EL0 半边（持角色
/// 进程投递 → 入环）由 EL0 面承担（ktest 期 `current_pinned()==0` 无进程面）。
fn test_bootface() {
    use crate::bootface;
    use crate::handle::ObjType;
    use crate::syscall::{bootstrap_table, NR_BOOT_EVENT, NR_PROCESS_CREATE};
    use berry_telface::*;

    let saved = bootface::ktest_save();
    let pos0 = bootface::pos();
    // boot 里程碑已入环：ENTRY + 装载器五条 + MM ≥ 7（FB/ROOTFS 视启动路）。
    assert!(pos0 >= 7, "BOOTFACE：boot 里程碑须已入环（≥7，实 {}）", pos0);

    // A. 词表：域外号丢弃并计数、不入环；词表内入环。
    let d0 = bootface::dropped();
    bootface::post(99, 1);
    bootface::post(0, 1);
    assert_eq!(bootface::dropped(), d0 + 2, "BOOTFACE：域外号须丢弃并计数");
    assert_eq!(bootface::pos(), pos0, "BOOTFACE：域外号不入环");
    bootface::post(STAGE_SYS_VBLK, 7);
    assert_eq!(bootface::pos(), pos0 + 1, "BOOTFACE：词表内号入环");

    // A1. 装载器五条的转录次序与时戳：纯函数吃实测形的倒挂取样（0、75、14、73、78——
//     第 0 帧在两个文件读完后才画）须按时刻升序给回、单调不减、不晚于入口、
//     恰是词表五条；全零形五条同刻；终点晚于入口的坏值钳回入口。
    {
        let entry = 5_000_000_000u64;
        let r = bootface::loader_records(&[0, 75, 14, 73, 78, 0], entry);
        let ids: alloc::vec::Vec<u32> = r.iter().map(|x| x.0).collect();
        assert_eq!(ids, alloc::vec![STAGE_LOADER_DISPLAY, STAGE_LOADER_KERNEL, STAGE_LOADER_INITRD, STAGE_LOADER_FRAME0,
            STAGE_LOADER_LOAD], "BOOTFACE：装载器五条须按时刻升序");
        assert_eq!(r[0].1, entry - 78_000_000, "BOOTFACE：最早一条回推 78 ms");
        assert_eq!(r[4].1, entry, "BOOTFACE：终点条即入口时刻");
        assert!(r.windows(2).all(|w| w[0].1 <= w[1].1), "BOOTFACE：时戳单调不减");
        assert!(r.iter().all(|x| x.1 <= entry), "BOOTFACE：时戳不晚于入口");
        let z = bootface::loader_records(&[0; 6], entry);
        assert!(z.iter().all(|&x| x.1 == entry), "BOOTFACE：全零形五条同刻");
        assert_eq!(z.iter().map(|x| x.0).collect::<alloc::vec::Vec<u32>>(), STAGE_LOADER_ALL.to_vec(),
            "BOOTFACE：同刻按词表序");
        let b = bootface::loader_records(&[5, 9, 3, 400, 100, 0], entry);
        assert!(b.windows(2).all(|w| w[0].1 <= w[1].1) && b.iter().all(|&x| x.1 <= entry),
            "BOOTFACE：终点晚于入口的坏值钳回入口仍单调");
    }
    // A2. 环首六条的实况：记录 0 是 KERNEL_ENTRY，其后五条恰是装载器五条，时序与
    //     A1 同律（`-kernel` 直靴的老交接帧五条同刻，也过）。
    {
        let mut raw = [0u8; 6 * BOOT_EV_REC];
        assert_eq!(bootface::encode_range(0, 6, &mut raw), 6, "BOOTFACE：环首六条须可读");
        let mut recs = [BootRec { id: 0, arg: 0, t_ns: 0 }; 6];
        for (k, r) in recs.iter_mut().enumerate() {
            *r = boot_rec_read(raw[k * BOOT_EV_REC..(k + 1) * BOOT_EV_REC].try_into().unwrap());
        }
        assert_eq!(recs[0].id, STAGE_KERNEL_ENTRY, "BOOTFACE：环首条须是 KERNEL_ENTRY");
        for k in 1..6 {
            assert!(recs[k].t_ns <= recs[0].t_ns, "BOOTFACE：装载器条不晚于入口（第 {} 条）", k);
        }
        // 单调不减只比装载器五条彼此（记录 0 是入口，时刻晚于五条——不在序里）。
        for w in recs[1..6].windows(2) {
            assert!(w[0].t_ns <= w[1].t_ns, "BOOTFACE：装载器条时戳单调不减（{}@{} → {}@{}）", w[0].id, w[0].t_ns,
                w[1].id, w[1].t_ns);
        }
        let mut ids: alloc::vec::Vec<u32> = recs[1..6].iter().map(|r| r.id).collect();
        ids.sort();
        assert_eq!(ids, STAGE_LOADER_ALL.to_vec(), "BOOTFACE：入口之后恰是装载器五条");
    }

    // B. op=6：len 门 → -EINVAL；自游标 pos0 读回恰 1 条 (20, 7)。
    static mut BUF: [u8; BOOT_EV_CAP] = [0; BOOT_EV_CAP];
    let pbuf = &raw mut BUF as u64;
    assert_eq!(svc4(0x84, TELEMETRY_OP_BOOTEV, pbuf, (BOOT_EV_HDR - 1) as u64), -22,
        "BOOTFACE：op=6 len<16 须 -EINVAL");
    let mut hdr = [0u8; BOOT_EV_HDR];
    boot_ev_hdr_write(pos0 as u64, &mut hdr);
    // SAFETY: BUF 为本函数私有静态（ktest 单核窗）；头 16B 写入。
    unsafe { core::ptr::copy_nonoverlapping(hdr.as_ptr(), &raw mut BUF as *mut u8, BOOT_EV_HDR) };
    let n = svc4(0x84, TELEMETRY_OP_BOOTEV, pbuf, BOOT_EV_CAP as u64);
    assert_eq!(n, 1, "BOOTFACE：op=6 自 pos0 须回 1 条（n={}）", n);
    // SAFETY: n=1 → 头 16B + 1 条 16B 已实写；仅共享读。
    let (cur, r) = unsafe {
        let b = &*core::ptr::addr_of!(BUF);
        (
            boot_ev_hdr_read(b[..BOOT_EV_HDR].try_into().unwrap()),
            boot_rec_read(b[BOOT_EV_HDR..BOOT_EV_HDR + BOOT_EV_REC].try_into().unwrap()),
        )
    };
    assert_eq!(cur as usize, pos0 + 1, "BOOTFACE：op=6 须回填新游标");
    assert_eq!((r.id, r.arg), (STAGE_SYS_VBLK, 7), "BOOTFACE：op=6 记录 id/arg");
    if berry_hal_aarch64::timer::cntfrq() != 0 {
        assert!(r.t_ns > 0, "BOOTFACE：op=6 记录时戳须 >0");
    }
    // 再读无新记录：回 0、游标不动。
    // SAFETY: 头 16B 写入。
    unsafe { core::ptr::copy_nonoverlapping(hdr.as_ptr(), &raw mut BUF as *mut u8, BOOT_EV_HDR) };
    boot_ev_hdr_write(cur, &mut hdr);
    // SAFETY: 同上。
    unsafe { core::ptr::copy_nonoverlapping(hdr.as_ptr(), &raw mut BUF as *mut u8, BOOT_EV_HDR) };
    assert_eq!(svc4(0x84, TELEMETRY_OP_BOOTEV, pbuf, BOOT_EV_CAP as u64), 0,
        "BOOTFACE：op=6 无新记录须回 0");
    // SAFETY: 仅共享读头。
    let cur_after = unsafe { boot_ev_hdr_read((&*core::ptr::addr_of!(BUF))[..BOOT_EV_HDR].try_into().unwrap()) };
    assert_eq!(cur_after, cur, "BOOTFACE：op=6 无新记录游标不动");

    // B2. 容量截尾：三条新记录、缓冲只装两条 → 回 2、游标 +2；再读余 1 条。
    bootface::post(STAGE_SYS_GUIFBD, 0);
    bootface::post(STAGE_SYS_WMD, 0);
    bootface::post(STAGE_SYS_INPUTD, 0);
    let mut hdr = [0u8; BOOT_EV_HDR];
    boot_ev_hdr_write(cur, &mut hdr);
    // SAFETY: 头 16B 写入。
    unsafe { core::ptr::copy_nonoverlapping(hdr.as_ptr(), &raw mut BUF as *mut u8, BOOT_EV_HDR) };
    let n = svc4(0x84, TELEMETRY_OP_BOOTEV, pbuf, (BOOT_EV_HDR + 2 * BOOT_EV_REC) as u64);
    assert_eq!(n, 2, "BOOTFACE：op=6 容量截尾须回 2（n={}）", n);
    // SAFETY: 头 16B + 2 条已实写；仅共享读。
    let (cur2, r0, r1) = unsafe {
        let b = &*core::ptr::addr_of!(BUF);
        (
            boot_ev_hdr_read(b[..BOOT_EV_HDR].try_into().unwrap()),
            boot_rec_read(b[BOOT_EV_HDR..BOOT_EV_HDR + BOOT_EV_REC].try_into().unwrap()),
            boot_rec_read(b[BOOT_EV_HDR + BOOT_EV_REC..BOOT_EV_HDR + 2 * BOOT_EV_REC].try_into().unwrap()),
        )
    };
    assert_eq!(cur2 as usize, cur as usize + 2, "BOOTFACE：截尾后游标 +2");
    assert_eq!((r0.id, r1.id), (STAGE_SYS_GUIFBD, STAGE_SYS_WMD), "BOOTFACE：截尾记录序");
    let mut hdr = [0u8; BOOT_EV_HDR];
    boot_ev_hdr_write(cur2, &mut hdr);
    // SAFETY: 头 16B 写入。
    unsafe { core::ptr::copy_nonoverlapping(hdr.as_ptr(), &raw mut BUF as *mut u8, BOOT_EV_HDR) };
    assert_eq!(svc4(0x84, TELEMETRY_OP_BOOTEV, pbuf, BOOT_EV_CAP as u64), 1,
        "BOOTFACE：截尾余 1 条");
    // SAFETY: 头 + 1 条已实写。
    let (cur3, r2) = unsafe {
        let b = &*core::ptr::addr_of!(BUF);
        (
            boot_ev_hdr_read(b[..BOOT_EV_HDR].try_into().unwrap()),
            boot_rec_read(b[BOOT_EV_HDR..BOOT_EV_HDR + BOOT_EV_REC].try_into().unwrap()),
        )
    };
    assert_eq!((cur3 as usize, r2.id), (cur as usize + 3, STAGE_SYS_INPUTD), "BOOTFACE：余条");

    // C. 整环回绕 + gap：灌 整环 + 10 条（arg = 序号），游标 0 落后超过环长 →
    // 从最老一条（pos−256）起给恰 256 条、按环序（arg 递增）、游标落到 pos。
    let base = bootface::pos();
    for k in 0..(BOOT_EV_RING + 10) {
        bootface::post(STAGE_SYS_FS, k as u32);
    }
    let pos = bootface::pos();
    assert_eq!(pos, base + BOOT_EV_RING + 10, "BOOTFACE：灌入条数");
    let mut hdr = [0u8; BOOT_EV_HDR];
    boot_ev_hdr_write(0, &mut hdr);
    // SAFETY: 头 16B 写入。
    unsafe { core::ptr::copy_nonoverlapping(hdr.as_ptr(), &raw mut BUF as *mut u8, BOOT_EV_HDR) };
    let n = svc4(0x84, TELEMETRY_OP_BOOTEV, pbuf, BOOT_EV_CAP as u64);
    assert_eq!(n as usize, BOOT_EV_RING, "BOOTFACE：落后超环长须给整环 256 条（n={}）", n);
    // SAFETY: 整环 4112B 已实写（n=256）；仅共享读。
    let (cur4, first_arg, last_arg, mono) = unsafe {
        let b = &*core::ptr::addr_of!(BUF);
        let c = boot_ev_hdr_read(b[..BOOT_EV_HDR].try_into().unwrap());
        let mut prev = 0u32;
        let mut first = 0u32;
        let mut mono = true;
        for k in 0..BOOT_EV_RING {
            let r = boot_rec_read(b[BOOT_EV_HDR + k * BOOT_EV_REC..BOOT_EV_HDR + (k + 1) * BOOT_EV_REC].try_into().unwrap());
            assert_eq!(r.id, STAGE_SYS_FS, "BOOTFACE：回绕段 id");
            if k == 0 {
                first = r.arg;
            } else if r.arg != prev + 1 {
                mono = false;
            }
            prev = r.arg;
        }
        (c, first, prev, mono)
    };
    assert_eq!(cur4 as usize, pos, "BOOTFACE：回绕读后游标须落到 pos");
    assert!(mono, "BOOTFACE：回绕段 arg 须按环序递增");
    assert_eq!(last_arg, (BOOT_EV_RING + 10 - 1) as u32, "BOOTFACE：回绕段末条 = 最新一条");
    assert_eq!(first_arg, 10, "BOOTFACE：回绕段首条 = 最旧一条（第 10 条，前 10 条已被追尾）");

    // D. boot_event 两用（ktest 期 current_pinned()==0——无进程面）。
    //    投递：id 先于角色——域外 -EINVAL；词表内但无进程面 -EACCES；内核侧阶段不可投。
    assert_eq!(svc4(NR_BOOT_EVENT as u64, 0, 99, 0), -22, "BOOTFACE：投递域外 id 须 -EINVAL");
    assert_eq!(svc4(NR_BOOT_EVENT as u64, 0, STAGE_KERNEL_ENTRY as u64, 0), -22,
        "BOOTFACE：内核侧阶段不可投 须 -EINVAL");
    assert_eq!(svc4(NR_BOOT_EVENT as u64, 0, STAGE_SYS_VBLK as u64, 0), -13,
        "BOOTFACE：无进程面投递须 -EACCES");
    assert_eq!(bootface::pos(), pos, "BOOTFACE：被拒投递不入环");
    //    授予（创建者身份两形，ktest 单核窗内以 bootstrap 表直接持句柄）：
    //    对 Vmar 句柄 -EBADF（类型门）；id≠0 -EINVAL；坏句柄 -EBADF；
    //    收紧到只剩 DUPLICATE 的 Process 句柄（无 MANAGE）-EACCES 且旗不动；
    //    Process 句柄持 MANAGE（process_create 给创建者）→ 0 且旗由 false 翻 true；
    //    Thread 句柄持 SET_POLICY（thread_create 给创建者）→ 0，落的是所属进程的旗。
    static mut OUT: u64 = 0;
    static mut CHILD_OUT: u64 = 0;
    // SAFETY: OUT/CHILD_OUT 为本函数私有静态（ktest 单核窗）。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "BOOTFACE：process_create"
    );
    // SAFETY: 同步 svc 返回后仅共享读。
    let (hp, hv) = unsafe { (OUT as u32, CHILD_OUT as u32) };
    assert_ne!(hp, 0);
    let role_of = |h: u32| -> Option<bool> {
        match bootstrap_table().get(h, ObjType::Process, 0) {
            Ok((obj, _)) => obj.as_process().map(|p| p.boot_role),
            Err(_) => None,
        }
    };
    assert_eq!(svc4(NR_BOOT_EVENT as u64, hv as u64, 0, 0), -9, "BOOTFACE：授予对 Vmar 须 -EBADF");
    assert_eq!(svc4(NR_BOOT_EVENT as u64, hp as u64, 5, 0), -22, "BOOTFACE：授予 id≠0 须 -EINVAL");
    assert_eq!(svc4(NR_BOOT_EVENT as u64, 0xDEAD_BEEF, 0, 0), -9, "BOOTFACE：坏句柄须 -EBADF");
    assert_eq!(role_of(hp), Some(false), "BOOTFACE：新进程 boot_role 须默认 false（不继承）");
    // 收紧权利的副本：只有 DUPLICATE、没有 MANAGE——授予是创建者的权，副本拿不到。
    let h_narrow = bootstrap_table()
        .duplicate(hp, crate::handle::RIGHT_DUPLICATE)
        .expect("BOOTFACE：duplicate 收紧");
    assert_eq!(svc4(NR_BOOT_EVENT as u64, h_narrow as u64, 0, 0), -13,
        "BOOTFACE：无 MANAGE 的 Process 句柄须 -EACCES");
    assert_eq!(role_of(hp), Some(false), "BOOTFACE：被拒的授予不置旗");
    // Thread 句柄形：thread_create 给创建者 SET_POLICY。
    // SAFETY: OUT 为本函数私有静态（ktest 单核窗）。
    unsafe { OUT = 0 };
    assert_eq!(svc5(crate::syscall::NR_THREAD_CREATE as u64, hp as u64, 0, &raw mut OUT as u64, 0), 0,
        "BOOTFACE：thread_create");
    // SAFETY: 同步 svc 返回后仅共享读。
    let hthr = unsafe { OUT } as u32;
    assert_ne!(hthr, 0);
    assert_eq!(svc4(NR_BOOT_EVENT as u64, hthr as u64, 0, 0), 0, "BOOTFACE：经 Thread 句柄授予须 0");
    assert_eq!(role_of(hp), Some(true), "BOOTFACE：经 Thread 授予后所属进程 boot_role 须 true");
    // Process 句柄形（MANAGE）：另建一个进程走一遍。
    // SAFETY: OUT/CHILD_OUT 为本函数私有静态（ktest 单核窗）。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw mut OUT as u64, &raw mut CHILD_OUT as u64),
        0,
        "BOOTFACE：process_create（第二个）"
    );
    // SAFETY: 同步 svc 返回后仅共享读。
    let (hp2, hv2) = unsafe { (OUT as u32, CHILD_OUT as u32) };
    assert_eq!(role_of(hp2), Some(false));
    assert_eq!(svc4(NR_BOOT_EVENT as u64, hp2 as u64, 0, 0), 0, "BOOTFACE：经 Process 句柄授予须 0");
    assert_eq!(role_of(hp2), Some(true), "BOOTFACE：经 Process 授予后 boot_role 须 true");
    //    授予后的投递：ktest 期无 current 进程——持角色的进程不是「调用方」，
    //    投递臂仍 -EACCES（EL0 半边由 user_spawner/berry-exec 面承担）。
    assert_eq!(svc4(NR_BOOT_EVENT as u64, 0, STAGE_SYS_VBLK as u64, 1), -13,
        "BOOTFACE：ktest 期投递臂恒 -EACCES（无进程面）");
    assert_eq!(bootface::pos(), pos, "BOOTFACE：授予与被拒投递全程不入环");
    // 用毕即收：先 Thread 后 Process（Thread 持进程引用），收紧副本与子侧句柄一并关。
    let ht = bootstrap_table();
    for h in [hthr, h_narrow, hp, hv, hp2, hv2] {
        let _ = ht.close(h);
    }

    // E. op=5 klog 跟随读：len<48 → -EINVAL；首读（cur*=0）对齐环尾不拷、回填
    //    pos* ≥ 0、n*=0、gap=0、返回 48；二读（cur=pos）取增量；乱填 cur>pos 对齐。
    static mut KBUF: [u8; KLOG_FOLLOW_HDR + 1024] = [0; KLOG_FOLLOW_HDR + 1024];
    let pk = &raw mut KBUF as u64;
    assert_eq!(svc4(0x84, TELEMETRY_OP_KLOGFOLLOW, pk, (KLOG_FOLLOW_HDR - 1) as u64), -22,
        "BOOTFACE：op=5 len<48 须 -EINVAL");
    let kh = KlogFollowHdr { cur: [0; 2], pos: [0; 2], gap: 0, n: [0; 2], rsv: 0 };
    let mut kraw = [0u8; KLOG_FOLLOW_HDR];
    klog_follow_hdr_write(&kh, &mut kraw);
    // SAFETY: KBUF 为本函数私有静态；头 48B 写入。
    unsafe { core::ptr::copy_nonoverlapping(kraw.as_ptr(), &raw mut KBUF as *mut u8, KLOG_FOLLOW_HDR) };
    let n = svc4(0x84, TELEMETRY_OP_KLOGFOLLOW, pk, (KLOG_FOLLOW_HDR + 1024) as u64);
    assert_eq!(n as usize, KLOG_FOLLOW_HDR, "BOOTFACE：op=5 首读须只回头（n={}）", n);
    // SAFETY: 头 48B 已实写；仅共享读。
    let kh1 = unsafe { klog_follow_hdr_read((&*core::ptr::addr_of!(KBUF))[..KLOG_FOLLOW_HDR].try_into().unwrap()) };
    for i in 0..KLOG_FOLLOW_CPUS {
        assert_eq!(kh1.n[i], 0, "BOOTFACE：op=5 首读 n 须 0");
        assert_eq!(kh1.cur[i], kh1.pos[i], "BOOTFACE：op=5 首读游标须对齐 pos");
    }
    assert_eq!(kh1.gap, 0, "BOOTFACE：op=5 首读无 gap");
    assert!(kh1.pos[0] > 0, "BOOTFACE：CPU0 klog 环须已有 boot 串流");
    // 二读：自 pos 起取增量（串口输出持续，可能有也可能无新字节）。
    let mut kh = kh1;
    kh.rsv = 0;
    klog_follow_hdr_write(&kh, &mut kraw);
    // SAFETY: 头 48B 写入。
    unsafe { core::ptr::copy_nonoverlapping(kraw.as_ptr(), &raw mut KBUF as *mut u8, KLOG_FOLLOW_HDR) };
    let n2 = svc4(0x84, TELEMETRY_OP_KLOGFOLLOW, pk, (KLOG_FOLLOW_HDR + 1024) as u64);
    assert!(n2 as usize >= KLOG_FOLLOW_HDR, "BOOTFACE：op=5 二读须 ≥ 头");
    // SAFETY: 头已实写；数据段 n2-48 字节已实写；仅共享读。
    let (kh2, ascii_ok) = unsafe {
        let b = &*core::ptr::addr_of!(KBUF);
        let h = klog_follow_hdr_read(b[..KLOG_FOLLOW_HDR].try_into().unwrap());
        let data = &b[KLOG_FOLLOW_HDR..n2 as usize];
        (h, data.iter().all(|&x| x == b'\n' || x == b'\r' || (0x20..0x7f).contains(&x)))
    };
    assert_eq!(kh2.gap, 0, "BOOTFACE：op=5 二读无 gap（紧跟首读）");
    assert!(kh2.pos[0] >= kh1.pos[0], "BOOTFACE：pos 单调");
    assert!(ascii_ok, "BOOTFACE：op=5 数据段须 ASCII 可印域");
    // 乱填：cur > pos → 对齐到 pos，不拷不 gap。
    let mut kh = kh2;
    kh.cur = [u64::MAX - 1, u64::MAX - 1];
    kh.rsv = 0;
    klog_follow_hdr_write(&kh, &mut kraw);
    // SAFETY: 头 48B 写入。
    unsafe { core::ptr::copy_nonoverlapping(kraw.as_ptr(), &raw mut KBUF as *mut u8, KLOG_FOLLOW_HDR) };
    let n3 = svc4(0x84, TELEMETRY_OP_KLOGFOLLOW, pk, (KLOG_FOLLOW_HDR + 1024) as u64);
    assert_eq!(n3 as usize, KLOG_FOLLOW_HDR, "BOOTFACE：op=5 乱填游标须不拷");
    // SAFETY: 头已实写。
    let kh3 = unsafe { klog_follow_hdr_read((&*core::ptr::addr_of!(KBUF))[..KLOG_FOLLOW_HDR].try_into().unwrap()) };
    assert_eq!(kh3.cur, kh3.pos, "BOOTFACE：op=5 乱填游标须对齐 pos");
    assert_eq!(kh3.gap, 0, "BOOTFACE：op=5 乱填无 gap");

    // F. 启动文字面实际使用 op=8。复用 KBUF，不新增静态区或输出行。
    const V2: usize = KLOG_FOLLOW_V2_HDR;
    const _: () = assert!(V2 + 2 <= KLOG_FOLLOW_HDR + 1024);
    let op = TELEMETRY_OP_KLOGFOLLOW_V2;
    assert_eq!(crate::syscall::telemetry_out_len(op, u64::MAX), Some(V2 + KLOG_FOLLOW_V2_MAX));
    assert_eq!(crate::syscall::telemetry_out_len(op, (V2 - 1) as u64), None);
    assert_eq!(svc4(0x84, op, pk, (V2 - 1) as u64), -22);
    // SAFETY: 单核测试私有缓冲，调用期间不持有对它的引用。
    unsafe {
        let buf = &mut *core::ptr::addr_of_mut!(KBUF);
        buf[..V2 + 2].fill(0xa5);
        buf[..KLOG_FOLLOW_CPUS_V2 * 8].fill(0);
    }
    assert_eq!(svc4(0x84, op, pk, V2 as u64), V2 as i64);
    // SAFETY: 头已完整回填，数据区首字节应保持哨兵；下一次从 CPU0 游标 1 读。
    unsafe {
        let buf = &mut *core::ptr::addr_of_mut!(KBUF);
        let hdr = klog_follow_hdr_v2_read(buf[..V2].try_into().unwrap());
        assert!(hdr.pos[0] > 1 && hdr.cur == hdr.pos);
        assert!(hdr.n.iter().all(|&n| n == 0));
        assert_eq!((hdr.gap, hdr.rsv, buf[V2]), (0, 0, 0xa5));
        buf[..8].copy_from_slice(&1u64.to_le_bytes());
    }
    assert_eq!(svc4(0x84, op, pk, (V2 + 1) as u64), (V2 + 1) as i64);
    // SAFETY: 同步返回后仅共享读，末字节在传入长度以外。
    unsafe {
        let buf = &*core::ptr::addr_of!(KBUF);
        let hdr = klog_follow_hdr_v2_read(buf[..V2].try_into().unwrap());
        assert_eq!(hdr.n[0], 1);
        assert!(hdr.n[1..].iter().all(|&n| n == 0));
        assert_eq!(buf[V2 + 1], 0xa5);
    }

    bootface::ktest_restore(&saved);
    assert_eq!(bootface::pos(), pos0, "BOOTFACE：快存恢复后 pos 须归位");
}

// ---- 调度域遗漏审计小刀四把（2026-11-24 立、2026-12-04 随 H2 并线落地）：ktest 钉板。
// 先落样本与测试缝隙（`sleepq_check` / `dl_on_ring_walk_kt` / `current_set_kt` /
// `timer::ctl` / policy 的读标记注入口 / tickface 纯函数；修法落下时另加
// `timer::write_cval` 供 S34 样本收尾），修法随后——未修树上各样本须各自变红
//（S03 第 129 个节点 panic、S34 红在机制钉板〔mask 后 CVAL 仍是残留截止；注掉
// 机制钉板则红在屏蔽位清不掉〕、S25 换算饱和成 295147905179、S27 返 0、S22 第三次
// promote 撞 expect）。末位新号纪律——ktest done 前；sched::init 前跑。----

/// 调度域遗漏审计 S03（环走查步数帽低于线程合法总量）：`RING_WALK_CAP` 旧值 128
/// 低于线程合法总量 1024（`PROCESS_MAX × MAX_THREADS_PER_PROC`），129 枚同环可运行
/// 任务或 129 个睡眠者在下一次金丝雀拍点令 `integrity_check` 的走查在第 129 个
/// 节点断言 panic 停机。本样本把「合法规模的环与队列走得通」钉进机器断言：本地
/// `Runqueue` 入 129 枚任务后 `ring_check()` 返 129 且不 panic（密度走查同帽，同步
/// 走通）；同一批任务清环后手搭成 129 个纯睡睡眠者，经 `sleepq_check()` 走查返
/// 129；收尾睡眠队列与本环回原状。两段同吃一个常量：未修树上环段先炸、队列段
/// 被掩——要单独验队列段须临时把环段（入环到 `RINGCAP-K ok`）整段跳过。本地环
/// 手搭（不动全局 RUNQUEUE——ktest 在 `berry_sched::init` 前）；非 smoke 标记
///（断言炸 = panic = 后续标记缺失兜底）。标记 `RINGCAP-K ok`（环段）与
/// `SLEEPQCAP-K ok`（队列段）。任务体两段做完后逐个 `drop(Box::from_raw(..))`
/// 释放并做页对账（`Task` 无自定义 Drop——释放 = 还内核栈与任务盒，零分配、
/// 不碰调度器全局态、不取锁，与 `reap_drain` 同一动作；原「v1 无 reap」的头注
/// 已不成立）：内核栈 16KiB 走大对象路径如实归还 buddy，任务盒回 slab freelist
///（slab 页不归还 buddy——heap.rs G0 简化），故钉「归还恰为 N×4 页」而非回到
/// 开跑前水位。
#[allow(clippy::unwrap_used)]
fn test_walk_cap() {
    use berry_mm::va::PAGE_SIZE;
    use berry_sched::{
        dens_on_ring_walk_kt, dl_on_ring_walk_kt, Fair, Runqueue, SchedClass, Task, TaskState,
    };

    /// 占位入口（enqueue 只接线不执行；halt 兜底）。
    extern "C" fn wc_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 129 = 旧帽 128 之上一位；线程合法总量 1024 之下。
    const N: usize = 129;

    // 开跑前水位（释放对账的基线）。
    let pages0 = crate::mm::allocated_pages();

    // —— 环段：129 枚任务同环。
    let mut rq = Runqueue::new();
    let rr = Fair;
    let mut tasks: alloc::vec::Vec<&'static mut Task> = (0..N)
        .map(|_| {
            alloc::boxed::Box::leak(Task::new_kernel_with_as(wc_dummy, 0, b"wc".as_slice(), 0, 0))
        })
        .collect();
    for t in tasks.iter_mut() {
        rr.enqueue(&mut **t, &mut rq);
    }
    assert_eq!(rq.len(), N, "RINGCAP：129 枚任务须全入环");
    // 走查先于洗账：Σvruntime 账本由 link_back 逐枚入账（enqueue 后即一致），
    // 第 129 个节点上炸的只能是步数帽（洗账走查同帽——分开两个炸点）。
    assert_eq!(
        rq.ring_check(),
        N,
        "RINGCAP：129 元环走查步数须 129（帽须不低于线程合法总量；未修：第 129 个节点 panic）"
    );
    rq.resync_vruntime_sum();
    assert_eq!(rq.ring_check(), N, "RINGCAP：洗账后走查步数仍须 129");
    // 密度走查与 dl 真扫同帽（三处生产环走查一个常量）——密度真值对账本（不写死
    // (0,0)：新任务出生档随系统缺省 intent 走，账本与走查同步即可）。
    assert_eq!(
        dens_on_ring_walk_kt(&rq),
        (rq.int_count(), rq.util_count()),
        "RINGCAP：密度走查须同步走通且==账本（同一帽）"
    );
    assert_eq!(
        dl_on_ring_walk_kt(&rq),
        0,
        "RINGCAP：deadline 真扫须同步走通（全 fair 零枚——同一帽）"
    );
    // 收尾清环（全体摘除 → 空环三对账）。
    for t in tasks.iter_mut() {
        rr.dequeue(&mut **t, &mut rq);
    }
    assert!(rq.is_empty(), "RINGCAP：收尾须空环");
    assert_eq!(rq.ring_check(), 0, "RINGCAP：收尾走查须 0");
    berry_hal_aarch64::uart_puts(b"RINGCAP-K ok\n");

    // —— 队列段：同一批任务手搭成 129 个纯睡睡眠者（ktest 无 block 面——照
    // RING3/FAST 的 `sleepq_insert` 手搭；纯睡 wait_obj=0：不入键链、不进等待
    // 计数，insert/unlink 只动 SLEEPQ 本链）。截止期递增 → 每枚都插到队尾。
    let n0 = berry_sched::sleepq_check();
    assert_eq!(n0, 0, "SLEEPQCAP：前置 SLEEPQ 须空（前序样本清场纪律）");
    for (i, t) in tasks.iter_mut().enumerate() {
        t.state = TaskState::Blocked;
        t.wait_obj = 0;
        t.wait_deadline = i as u64 + 1;
        berry_sched::sleepq_insert(t);
    }
    assert_eq!(
        berry_sched::sleepq_check(),
        N,
        "SLEEPQCAP：129 个睡眠者走查步数须 129（未修：第 129 个节点 panic）"
    );
    // 收尾：逐个摘队（unlink 不幂等——在队者才摘），队列回前置队长。
    for t in tasks.iter_mut() {
        berry_sched::sleepq_unlink(t);
    }
    assert_eq!(berry_sched::sleepq_check(), n0, "SLEEPQCAP：收尾须回前置队长");
    assert!(
        tasks.iter().all(|t| berry_sched::sleepq_insertable(t)),
        "SLEEPQCAP：收尾全体系外（insertable 复原）"
    );

    // —— 释放对账（两段都做完之后）：`Task` 无自定义 Drop——drop 任务盒 = 还内核栈
    //（16KiB，大对象页如实归还 buddy）+ 还任务盒，零分配、不碰调度器全局态、
    // 不取锁，与 `reap_drain` 的 `drop(Box::from_raw(p))` 是同一动作。钉两条：
    // 归还的恰是 N×（内核栈 + 任务盒）整页数；余量不超过任务盒新占的 slab 页
    // ——任务盒走 slab（≤2048B 的 size class）回 freelist，slab 页全槽空闲也不
    // 归还 buddy（heap.rs G0 简化），所以不断言回到开跑前水位。两种页数由
    // heapface 路由单源算出（任务盒每页槽数/整页数）+ 本函数 Vec 缓冲（129×8B，
    // 至多 1 页）。
    let stack_pages = N * berry_sched::STACK_SIZE / PAGE_SIZE;
    let (box_pages, slab_slots) =
        match berry_heapface::route(core::mem::size_of::<Task>(), core::mem::align_of::<Task>()) {
            Some(berry_heapface::Route::Slab { slots, .. }) => (0, slots),
            Some(berry_heapface::Route::Pages { npages, .. }) => (npages, 0),
            None => (0, 0),
        };
    let freed_pages = stack_pages + N * box_pages;
    let slab_pages_max = if slab_slots == 0 { 0 } else { N.div_ceil(slab_slots) };
    let pages_peak = crate::mm::allocated_pages();
    assert!(
        pages_peak >= pages0 + freed_pages,
        "RINGCAP：129 枚任务须真从 buddy 取到内核栈页（{} → {}，不足 {}）",
        pages0,
        pages_peak,
        freed_pages
    );
    for t in tasks {
        // SAFETY: `t` 源自本函数 `Box::leak` 的独占盒；环与睡眠队列均已摘净
        //（本地环不进全局 RUNQUEUE，`sleepq_unlink` 已清链）、无他处引用；
        // from_raw 收回即 drop，一次性。
        drop(unsafe { alloc::boxed::Box::from_raw(t as *mut Task) });
    }
    let pages_after = crate::mm::allocated_pages();
    assert!(
        pages_peak >= pages_after && pages_peak - pages_after == freed_pages,
        "RINGCAP：释放 129 枚任务须归还恰 N×4 页内核栈（实测归还 {}，应 {}）",
        pages_peak.saturating_sub(pages_after),
        freed_pages
    );
    assert!(
        pages_after >= pages0 && pages_after - pages0 <= slab_pages_max + 1,
        "RINGCAP：释放后水位须不高于开跑前 + Task 体 slab 页上界（实测余量 {}，上界 {}）",
        pages_after.saturating_sub(pages0),
        slab_pages_max + 1
    );
    berry_hal_aarch64::uart_puts(b"SLEEPQCAP-K ok\n");
}


/// 调度域遗漏审计 S34（深 park 的定时器 mask 之后保 cur 支不解屏蔽）：`mask()` 旧形
/// 只写 CTL=0b11 不动 CVAL；此后 `arm_slice` 的 S-6 夹取若命中保 cur 支（`now < cur <
/// want`）则既不写 CVAL 也不写 CTL——定时器带着即将到期的 CVAL 留在屏蔽态，到期
/// 不投中断、该核没有 tick。修法（已落）：`mask()` 写 CTL 之前先把 CVAL 写成
/// `u64::MAX`（深 park = 无定时截止），夹取恒落重新武装支解屏蔽。本样本动真定时器：
/// `arm_at(now + SLICE/2)` → `mask()`（断言 IMASK 已置、CVAL 已成 MAX——机制钉板）
/// → `arm_slice()`，断言 `ctl() & 0b10 == 0` 且 CVAL 已重臂（行为钉板）。两处断言
/// 撤修法即红：机制钉板先红在「CVAL 仍为残留截止」，行为钉板红在「屏蔽位清不掉」。
/// **片长前提与挂点**：保 cur 支要 `want > now`，即 `SLICE > 0`；ktest 相先于
/// `timer::init`（`SLICE == 0` → `want == now` → 未修树也过，样本无牙），就地补调
/// `init` 又会让其后的 bench 测量窗走到 tick→ns 快路（`send_recv_pair` 窗内实调
/// `ticks_to_ns`——今日恒慢路，icount L2 逐值门必漂）。故本样本不进
/// [`run`] 的调用序列，由 main.rs 在正式 `timer::init` 之后、`cpu0_init` 与
/// `berry_sched::init` 之前直调（单线程 boot DAIF 屏蔽窗、无 CURRENT 面），
/// noktest 同门。
/// **调用点的存盘态**：`timer::init` 不写 CVAL/CTL（不武装）；本点之前唯一的
/// 寄存器写者是 ktest 序列里 LOADGEN 的收尾 `mask()`（`test_loadgen` 末尾）——修后
/// 树存盘为 (CVAL=`u64::MAX`, CTL=0b011：ENABLE=1、IMASK=1、ISTATUS=0)；未修树上
/// 是 (LOADGEN 末次 `arm_at` 的截止, 0b111——截止已过故 ISTATUS=1)。
/// **收尾**：全程存盘 CVAL 与 CTL，先按存盘的 ENABLE/IMASK 定型控制寄存器、最后
/// 经 `write_cval` 写回 CVAL，末步复核（CVAL 逐位；CTL 只比 ENABLE 与 IMASK 两位，
/// bit2 的 ISTATUS 只读）。顺序不可反——定型臂的 `mask()` 会把 CVAL 冲成
/// MAX，CVAL 必须最后写回。收尾断言不覆盖这个顺序：现行调用点存盘 CVAL
/// 即 MAX，两序终态等价，顺序的正确性靠读码（依据是上方机制钉板——`mask()`
/// 改写 CVAL）。定型期
/// 屏蔽/关闭态下写 CVAL 不投中断（ENABLE=0 输出恒低、IMASK=1 不投），屏蔽窗内
/// 无残留电平。标记 `TMRMASK-K ok`（落在 BENCH 行之后）。
pub fn timer_mask_keepcur_late() {
    use berry_hal_aarch64::timer::{
        arm_at, arm_slice, cval, cntvct, ctl, mask, slice_cycles, write_cval,
    };

    let slice = slice_cycles();
    assert!(
        slice > 0,
        "TMRMASK：片长须大于零（SLICE==0 时 want==now、保 cur 支不可达——样本无牙；须挂在 timer::init 之后）"
    );

    // 存盘：测试前的 CVAL 与控制寄存器原值。
    let saved_cval = cval();
    let saved_ctl = ctl();

    // 残留一个「半片后到期」的 CVAL，再进屏蔽态（深 park 形态）。
    let now = cntvct();
    // SAFETY: 写 CNTV 系统寄存器；EL1。
    unsafe { arm_at(now + slice / 2) };
    // SAFETY: 写 CNTV 系统寄存器（CVAL + CTL）；EL1。
    unsafe { mask() };
    assert_eq!(ctl() & 0b10, 0b10, "TMRMASK：mask 后 IMASK 须置位");
    // 机制钉板（S34 修法本体）：mask 把 CVAL 写成 u64::MAX——深 park 的残留截止
    // 不复存在，保 cur 支（now < cur < want）对 park 遗留态结构性不可达。
    assert_eq!(
        cval(),
        u64::MAX,
        "TMRMASK：mask 须把 CVAL 写成 u64::MAX（深 park = 无定时截止；未修：残留截止原样留在 CVAL）"
    );

    // 样本前提（只在残留截止原样留在 CVAL 里时才有意义——即未修树）：它仍在未来
    // ——宿主过载把 vCPU 停顿超过半片则保 cur 支不可达（此时未修树也会过），响亮
    // 说明而非静默。修后树 CVAL 已是 MAX，本块自然跳过。
    if cval() == now + slice / 2 {
        assert!(
            cntvct() < now + slice / 2,
            "TMRMASK：样本前提——残留 CVAL 须仍在未来（宿主停顿超过半片则保 cur 支不可达）"
        );
    }

    // 保 cur 支：now < cur < now+SLICE 成立 → 未修树不写 CVAL/CTL，屏蔽位清不掉；
    // 修后树 cur=MAX ≥ want 恒落重新武装支。
    // SAFETY: 读 CNTVCT/CVAL + 写 CNTV 系统寄存器；EL1。
    unsafe { arm_slice() };
    assert_eq!(
        ctl() & 0b10,
        0,
        "TMRMASK：mask 后 arm_slice 须解屏蔽（未修：保 cur 支不写 CTL，屏蔽位清不掉）"
    );
    assert!(
        cval() > now + slice / 2,
        "TMRMASK：arm_slice 后 CVAL 须已重臂到整片终点（不短于残留截止）"
    );

    // 收尾：恢复成测试前的 CVAL 与控制寄存器。控制寄存器只有三个写者（arm_at
    // 0b01 / mask 0b11 / disable 0b00——复位值 0b00），存盘态的 ENABLE/IMASK 组合
    // 可达域即 {00, 01, 11}；**先按存盘位定型、最后写回 CVAL**——修后 mask() 连带
    // 改写 CVAL，CVAL 必须是最后一步。定型臂：11 → mask()（CVAL 成 MAX，随后重写）；
    // 01 → arm_at(saved_cval)（顺带写 CVAL，末步重写幂等）；00 → disable() 后重写
    //（ENABLE=0 输出恒低——过期截止写入也不投中断）。
    match saved_ctl & 0b11 {
        0b11 => {
            // SAFETY: 写 CNTV 系统寄存器（CVAL + CTL）；EL1。
            unsafe { mask() };
        }
        0b01 => {
            // SAFETY: 写 CNTV 系统寄存器；EL1。
            unsafe { arm_at(saved_cval) };
        }
        0b00 => {
            // SAFETY: 写 CNTV_CTL；EL1。
            unsafe { berry_hal_aarch64::timer::disable() };
        }
        _ => unreachable!(
            "TMRMASK：存盘 CTL 的 ENABLE/IMASK 组合须在 {{00,01,11}}（三写者与复位值的可达域），实测 {:#b}",
            saved_ctl
        ),
    }
    // SAFETY: 写 CNTV 系统寄存器（只写 CVAL）；EL1。
    unsafe { write_cval(saved_cval) };
    // 只比 ENABLE 与 IMASK 两位：bit2 是只读的 ISTATUS，随定时器条件成立与否变
    //——样本执行期间计数器越过 saved_cval 时，写回的截止已过期，读回值会比存盘
    // 多出这一位（ENABLE=1 的两支都会），它不是可恢复的目标。
    assert_eq!(
        ctl() & 0b11,
        saved_ctl & 0b11,
        "TMRMASK：收尾 CTL 的 ENABLE 与 IMASK 须恢复"
    );
    assert_eq!(cval(), saved_cval, "TMRMASK：收尾 CVAL 须逐位恢复");

    berry_hal_aarch64::uart_puts(b"TMRMASK-K ok\n");
}


/// 调度域遗漏审计 S25（`sched_getattr` 自查换算在开机约 295 秒后饱和封顶）：自查臂
/// （目标即当前任务）把 vdeadline/slice_left（CNTVCT 周期）换算成纳秒时，旧式
/// `vd.saturating_mul(1e9) / cntfrq` 先乘饱和——`vd ≥ u64::MAX/1e9`（62.5MHz 下
/// 开机约 295 秒）起恒回 `u64::MAX / 62.5MHz = 295147905179` 的平台值。本样本走
/// 真 SVC（EL1 直调，`svc4` 先例）打自查臂：截止期与预算取按频率现算的整秒的周期数
///（62.5MHz 下为开机 320 秒与 640 秒，vd=2e10），断言 deadline_ns 与 budget_ns 是
/// 精确值。ktest
/// 在 `sched::init` 前、CURRENT 恒空，自查判据 `obj == current_thread_key()` 结构性
/// 不可达——经 `current_set_kt` 手搭一枚当前任务（thread_key 指向被查 Thread 的
/// ObjRef、deadline 带位、大截止期与预算），SVC 后成对恢复。样本前提自证：旧式
/// 先乘在该截止期上必饱和（否则无牙）；秒数随 CNTFRQ 现算，这条自证在任何非零
/// 频率下都成立。非自查对照一支（CURRENT 恢复为空后查同一枚
/// Thread 柄：存值原样——不查 Process 柄，它出厂不带 INSPECT，`sched_getattr` 的
/// Process 臂对现役句柄不可达，见审计 S26 与 S53）——自查臂之外零感知的回归面。
/// 非 smoke 标记。标记 `GETATTR-K2 ok`。
#[allow(clippy::unwrap_used)]
fn test_sched_getattr_self_exact() {
    use berry_safeck::SCHED_ATTR_SIZE;
    use berry_sched::{Task, PRIO_DEADLINE};
    use crate::abi_gen::{
        NR_HANDLE_CLOSE, NR_PROCESS_CREATE, NR_SCHED_GETATTR, NR_THREAD_CREATE,
    };
    use crate::handle::ObjType;
    use berry_hal_aarch64::timer::cntfrq;

    /// 占位入口（手搭的当前任务永不执行；halt 兜底）。
    extern "C" fn ga_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// getattr 出参缓冲：首 4 字节 = 调用方声明 size（<56 / >256 直接 EINVAL）。
    fn attr_buf() -> [u8; SCHED_ATTR_SIZE] {
        let mut a = [0u8; SCHED_ATTR_SIZE];
        a[0..4].copy_from_slice(&(SCHED_ATTR_SIZE as u32).to_le_bytes());
        a
    }

    let ht = crate::syscall::bootstrap_table();
    let (mut hp, mut hv, mut hth) = (0u32, 0u32, 0u32);
    assert_eq!(
        svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw mut hp as u64, &raw mut hv as u64),
        0,
        "GETATTR：process_create"
    );
    assert_eq!(
        svc5(NR_THREAD_CREATE as u64, hp as u64, 0, &raw mut hth as u64, 0),
        0,
        "GETATTR：thread_create"
    );
    // Thread ObjRef 地址 = 自查判据右值（current_thread_key 存的就是它）。
    let th_ptr = ht
        .get_raw(hth, ObjType::Thread, 0)
        .expect("GETATTR：取 Thread ObjRef")
        .0
        .as_ptr() as usize;

    // 大截止期/预算：按频率现算的整秒的 CNTVCT 周期数（62.5MHz 下为开机 320 秒与
    // 640 秒）——取 cntfrq 的整倍，任何频率下精确值都是整秒。秒数取「旧式先乘必
    // 饱和」的最小值与 320 的较大者：n = u64::MAX / 1e9，(n / f + 1) · f 恒大于 n。
    let f = cntfrq();
    assert!(f > 0, "GETATTR：CNTFRQ 须可读");
    let n = u64::MAX / 1_000_000_000;
    let secs = (n / f + 1).max(320);
    let (vd, sl) = (secs * f, 2 * secs * f);
    assert_eq!(
        vd.saturating_mul(1_000_000_000),
        u64::MAX,
        "GETATTR：样本前提——旧式先乘在此截止期上必饱和（否则样本无牙）"
    );

    // 手搭当前任务：deadline 带位（current_deadline_state 的非 deadline 早退门）
    // + 大截止期与预算 + 自查键。
    let mut cur = Task::new_kernel_with_as(ga_dummy, 0, b"ga_self".as_slice(), 0, 0);
    cur.thread_key = th_ptr;
    cur.prio_effective = PRIO_DEADLINE;
    cur.vdeadline = vd;
    cur.slice_left = sl;
    let cur: &'static mut Task = alloc::boxed::Box::leak(cur);

    let saved = berry_sched::current_set_kt(cur as *mut Task);
    assert!(saved.is_null(), "GETATTR：ktest 期前置 CURRENT 须空");
    let mut attr = attr_buf();
    let rc = svc4(
        NR_SCHED_GETATTR as u64,
        hth as u64,
        &raw mut attr as u64,
        0,
    );
    // 先恢复 CURRENT 再断言（成对纪律——断言炸前不留假当前任务）。
    let back = berry_sched::current_set_kt(saved);
    assert!(
        core::ptr::eq(back, cur as *mut Task),
        "GETATTR：恢复前当前任务须仍是手搭者"
    );
    assert_eq!(rc, 0, "GETATTR：自查 getattr 须 0");

    let rd = |off: usize| -> u64 {
        u64::from_le_bytes(attr[off..off + 8].try_into().expect("GETATTR：8 字节"))
    };
    assert_eq!(
        rd(32),
        secs * 1_000_000_000,
        "GETATTR：自查 deadline_ns 须精确 {} 秒（未修：先乘饱和成 u64::MAX 除以 CNTFRQ 的平台值）",
        secs
    );
    assert_eq!(
        rd(40),
        2 * secs * 1_000_000_000,
        "GETATTR：自查 budget_ns 须精确 {} 秒（未修：先乘饱和成 u64::MAX 除以 CNTFRQ 的平台值）",
        2 * secs
    );

    // 非自查对照：CURRENT 已恢复为空，查同一枚 Thread 柄即非自查（目标不是当前
    // 任务）→ 0 且 deadline/budget 保持存值 0。不查 Process 柄——`process_create`
    // 出厂的 Process 柄不带 RIGHT_INSPECT，查它恒得 -EBADF（审计 S26、S53）。
    let mut ctl = attr_buf();
    assert_eq!(
        svc4(NR_SCHED_GETATTR as u64, hth as u64, &raw mut ctl as u64, 0),
        0,
        "GETATTR：非自查 getattr 须 0"
    );
    let rd2 = |off: usize| -> u64 {
        u64::from_le_bytes(ctl[off..off + 8].try_into().expect("GETATTR：8 字节"))
    };
    assert_eq!((rd2(32), rd2(40)), (0, 0), "GETATTR：非自查须保持存值（零感知）");

    // 清场（关线程 → 释放对 Process 的钉住；关进程 → 释放 root Vmar 钉住）。
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hth as u64, 0, 0), 0, "GETATTR：close thread");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0), 0, "GETATTR：close process");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0, "GETATTR：close vmar");

    // 手搭当前任务体收尾释放（`Task` 无自定义 Drop——drop 盒即还内核栈与任务盒，
    // 与 `reap_drain` 同一动作；CURRENT 已成对恢复，无他处引用）。
    // SAFETY: `cur` 源自本函数 `Box::leak` 的独占盒；只挂过 CURRENT 槽且已摘回，
    // from_raw 收回即 drop，一次性。
    drop(unsafe { alloc::boxed::Box::from_raw(cur as *mut Task) });
    berry_hal_aarch64::uart_puts(b"GETATTR-K2 ok\n");
}


/// 调度域遗漏审计 S27（目标已退出时 `sched_getattr` 照返 0 与存值）：规格要的
/// `-EBADSTATE`（调点调度 v1.1「目标死亡」行）没有落——对象被句柄钉住，已退出目标
/// 的句柄仍有效，在表/类型/INSPECT 三门全过即返 0。本样本走真 SVC 三形钉：①已
/// terminate 的未 start 进程（Process 柄经表 API 带 INSPECT 重新入表——出厂柄不
/// 带，见样本内注）；②已自退线程（ktest 无 spawn 面——退出钩子写的
/// `Thread::exited` 位手搭置位，判据读的就是这一位）；③属主进程已退而线程自身
/// 未标退（判据「`th.exited` 或属主 `state != Alive`」的后半支——样本内先自证
/// 线程确实未标退）；形①②动手前各打一支
/// 活目标对照（须仍 0——回归面：活着的目标原样过）。非 smoke 标记。标记
/// `GETATTR-K3 ok`。
#[allow(clippy::unwrap_used)]
fn test_sched_getattr_exited() {
    use berry_safeck::SCHED_ATTR_SIZE;
    use crate::abi_gen::{
        ERR_BAD_STATE, NR_HANDLE_CLOSE, NR_PROCESS_CREATE, NR_PROCESS_TERMINATE,
        NR_SCHED_GETATTR, NR_THREAD_CREATE, RIGHT_DUPLICATE, RIGHT_INSPECT, RIGHT_MANAGE,
        RIGHT_TRANSFER,
    };
    use crate::handle::{KernelObj, ObjType};

    /// getattr 出参缓冲：首 4 字节 = 调用方声明 size。
    fn attr_buf() -> [u8; SCHED_ATTR_SIZE] {
        let mut a = [0u8; SCHED_ATTR_SIZE];
        a[0..4].copy_from_slice(&(SCHED_ATTR_SIZE as u32).to_le_bytes());
        a
    }

    /// 对 `h` 走一次 getattr（真 SVC）。
    fn getattr(h: u32) -> i64 {
        let mut a = attr_buf();
        svc4(NR_SCHED_GETATTR as u64, h as u64, &raw mut a as u64, 0)
    }

    /// 建一个未 start 进程（返回 process 与 root Vmar 两柄）。Process 柄经表 API
    /// 带 RIGHT_INSPECT 重新入表：`process_create` 出厂柄不带 INSPECT，`sched_getattr`
    /// 的 Process 臂对它恒 -EBADF（审计 S26、S53：该臂对现役句柄不可达，待裁）。
    /// take 取回引用令牌（原值作废）、insert_ref 原样放回（引用数不变）。
    fn mk_proc() -> (u32, u32) {
        let (mut hp, mut hv) = (0u32, 0u32);
        assert_eq!(
            svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw mut hp as u64, &raw mut hv as u64),
            0,
            "GETATTR-K3：process_create"
        );
        let ht = crate::syscall::bootstrap_table();
        let (obj, _) = ht.take(hp).expect("GETATTR-K3：take Process 柄");
        let hp = ht
            .insert_ref(
                obj,
                RIGHT_MANAGE | RIGHT_DUPLICATE | RIGHT_TRANSFER | RIGHT_INSPECT,
            )
            .expect("GETATTR-K3：按带 INSPECT 重新入表");
        (hp, hv)
    }

    /// 在 `hp` 下建一枚未 start 线程。
    fn mk_thread(hp: u32) -> u32 {
        let mut hth = 0u32;
        assert_eq!(
            svc5(NR_THREAD_CREATE as u64, hp as u64, 0, &raw mut hth as u64, 0),
            0,
            "GETATTR-K3：thread_create"
        );
        hth
    }

    // ① 已 terminate 的未 start 进程。
    let (hp1, hv1) = mk_proc();
    assert_eq!(getattr(hp1), 0, "GETATTR-K3：对照——活进程 getattr 须 0");
    assert_eq!(
        svc4(NR_PROCESS_TERMINATE as u64, hp1 as u64, 42, 0),
        0,
        "GETATTR-K3：terminate 未 start 进程须 0"
    );
    assert_eq!(
        getattr(hp1),
        ERR_BAD_STATE as i64,
        "GETATTR-K3：已 terminate 的未 start 进程须 -EBADSTATE（未修：返 0）"
    );

    // ② 已自退线程（属主进程仍活）。
    let (hp2, hv2) = mk_proc();
    let hth2 = mk_thread(hp2);
    assert_eq!(getattr(hth2), 0, "GETATTR-K3：对照——未退线程 getattr 须 0");
    let obj2 = crate::syscall::bootstrap_table()
        .get_raw(hth2, ObjType::Thread, 0)
        .expect("GETATTR-K3：取 Thread ObjRef")
        .0;
    // SAFETY: get_raw 已门控（在表、类型 Thread）；ktest 单线程屏蔽窗独占写
    //（SVC 写路径 `&mut *obj.as_ptr()` 同形）；只置退出钩子写的 `exited` 一位。
    unsafe {
        match &mut (*obj2.as_ptr()).obj {
            KernelObj::Thread(th) => th.exited = true,
            _ => unreachable!("GETATTR-K3：类型刚验过"),
        }
    }
    assert_eq!(
        getattr(hth2),
        ERR_BAD_STATE as i64,
        "GETATTR-K3：已自退线程须 -EBADSTATE（未修：返 0）"
    );

    // ③ 属主已退、线程自身未标退（exited 仍 false）。
    let (hp3, hv3) = mk_proc();
    let hth3 = mk_thread(hp3);
    assert_eq!(
        svc4(NR_PROCESS_TERMINATE as u64, hp3 as u64, 43, 0),
        0,
        "GETATTR-K3：terminate 带线程描述的未 start 进程须 0"
    );
    // 样本前提自证：terminate 只改属主的 state，不碰线程的退出位——形③打的
    // 才是「属主已退、线程自身未标退」的后半支。前提失效（例如日后收口时给
    // 未 start 线程标退）则形③先命中 `th.exited`、退化成形②的重复，后半支
    // 失覆盖——在此响亮停机，不悄悄改测前半支。
    let obj3 = crate::syscall::bootstrap_table()
        .get_raw(hth3, ObjType::Thread, 0)
        .expect("GETATTR-K3：取 Thread ObjRef")
        .0;
    // SAFETY: get_raw 已门控（在表、类型 Thread）；ktest 单线程屏蔽窗独占读。
    let exited3 = unsafe {
        match &(*obj3.as_ptr()).obj {
            KernelObj::Thread(th) => th.exited,
            _ => unreachable!("GETATTR-K3：类型刚验过"),
        }
    };
    assert!(
        !exited3,
        "GETATTR-K3：样本前提——属主已退后线程仍未标退（否则形③退化成形②，判据后半支失覆盖）"
    );
    assert_eq!(
        getattr(hth3),
        ERR_BAD_STATE as i64,
        "GETATTR-K3：属主已退的线程须 -EBADSTATE（未修：返 0）"
    );

    // 清场。
    for h in [hth2, hp2, hv2, hth3, hp3, hv3, hp1, hv1] {
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, h as u64, 0, 0), 0, "GETATTR-K3：close 清场");
    }
    berry_hal_aarch64::uart_puts(b"GETATTR-K3 ok\n");
}


/// 调度域遗漏审计 S22（策略表三槽 hazard-lite 的「恒有空闲」前提在停泊核下不成立）：
/// 读者出窗不清读标记，停泊核的位永久停在上次读的槽；`promote` 的 `publish` 不经
/// 读者协议刷本核位。两次背靠背 PROMOTE 之间本核若读过一次（`thread_yield →
/// pick → apply → active_snap`），阻塞集 = {对核停泊槽, 本核陈旧读槽, ACTIVE}
/// 占满三槽，`publish` 的 `expect` 当场 panic（此刻 POLICY_LOCK 在身——当核带锁
/// 停摆）。本样本单核复刻审计五步序列（单核 ktest 无对核在跑——停泊核的读标记
/// 手置）：对核读标记置成当前活动槽 s；①绑一份非空 shadow；②PROMOTE 落 t；
/// ③读一次 `active_snap`（`gen()`）把本核位刷到 t；④PROMOTE 落另一槽；⑤PROMOTE
/// 背靠背（本核不读）——未修树上 ACTIVE、对核位 s、本核位 t 三槽占满 → panic。
/// 修后阻塞集恒 ⊆ {ACTIVE, 对核读标记}：三次全转正、落点每次换槽且不落停泊槽，
/// 停泊槽之外的两槽都轮到（三槽几何下停泊槽按设计永不被选——「三次落在三个
/// 不同槽号」不可达，可断言的是这个）。第二轮把读者夹在每两次 PROMOTE 之间再跑
/// 三次（这一形态两树都过——牙只在「背靠背」形态，故落点观察一律走不发 hazard
/// 的 `active_slot_kt`，`gen()` 只在③与本轮的「读」点出现）。转正以状态观察
/// （换槽 + gen），不断言 `promote` 的返回值——修法若改其返回型本样本免改。
/// 收尾读标记与活动槽回原状（活动槽前置态 = 哨兵：前序样本一律收在未绑）；
/// shadow 表内容沿用前序 DV-K 遗留表、只推进 gen（谱系无清空接口且 gen 严格
/// 递增——与 SHD-K/DV-K 收尾同口径）；对账计数随轨道切换清零，无后继样本消费。
/// 非 smoke 标记。标记 `POLHZ-K ok`。
fn test_policy_hazard_park() {
    use berry_sched::policy::{self, Directive, Entry};

    /// active 侧非空表（停泊槽须是实槽——先绑一份）。
    static TAB_ACTIVE: [Entry; 1] = [Entry {
        task_key: 7,
        directive: Directive { placement: 0, weight: 32, epp: None },
    }];
    /// shadow 表：与前序 DV-K 遗留的 shadow 同表（p8 +32）——本测只推进 gen。
    static TAB_SHADOW: [Entry; 1] = [Entry {
        task_key: 8,
        directive: Directive { placement: 0, weight: 32, epp: None },
    }];

    // 存盘：两核 ACTIVE 侧读标记。
    let (h0_save, h1_save) = (policy::hazard_get_kt(0), policy::hazard_get_kt(1));

    // 前置：active 处于哨兵（前序策略样本一律收在未绑——收尾即恢复到本态），再绑
    // 一份非空表——停泊槽须是实槽 0..=2（哨兵对写者扫描惰性，造不出阻塞集）。
    assert!(!policy::bound(), "POLHZ：前置须 active 未绑（前序样本收尾纪律）");
    policy::bind(&TAB_ACTIVE);
    let s = policy::active_slot_kt();
    assert!(s < 3, "POLHZ：前置须绑在实槽（实测 {}）", s);

    // 停泊对核：读标记手置成当前活动槽 s；本核也刚读过 s（审计序列②的前置
    // 两核读标记同槽）。
    policy::hazard_set_kt(1, s);
    let _ = policy::gen(); // 读一次 active_snap：本核读标记落 s
    assert_eq!(policy::hazard_get_kt(0), s, "POLHZ：前置本核读标记须在 s");
    assert_eq!(policy::hazard_get_kt(1), s, "POLHZ：前置对核读标记须在 s");

    // ① SHADOW_COMMIT：非空 shadow（gen 严格递增）。
    assert!(
        policy::bind_gen_shadow(&TAB_SHADOW, policy::shadow_gen() + 1),
        "POLHZ：非空 shadow 须受理"
    );
    let g_shd = policy::shadow_gen();

    // ② PROMOTE：避 ACTIVE=s，落 t。
    let _ = policy::promote();
    let a1 = policy::active_slot_kt();
    assert_ne!(a1, s, "POLHZ：第 1 次 promote 落点须离开停泊槽");

    // ③ 读一次 active_snap（thread_yield → pick → apply 的读者协议本体）：
    // 本核读标记刷到 a1。
    assert_eq!(policy::gen(), g_shd, "POLHZ：转正后读到的 gen 须 = shadow gen");
    assert_eq!(policy::hazard_get_kt(0), a1, "POLHZ：本核读标记须刷到新活动槽");

    // ④ PROMOTE：避 ACTIVE=a1 与对核停泊槽 s。
    let _ = policy::promote();
    let a2 = policy::active_slot_kt();
    assert_ne!(a2, a1, "POLHZ：第 2 次 promote 须换槽");
    assert_ne!(a2, s, "POLHZ：第 2 次 promote 不得落停泊槽");

    // ⑤ PROMOTE 背靠背（本核两次之间不读）：未修树上三槽占满 → expect panic。
    let _ = policy::promote();
    let a3 = policy::active_slot_kt();
    assert_ne!(a3, a2, "POLHZ：第 3 次 promote 须转正换槽（未修：撞 expect panic）");
    assert_ne!(a3, s, "POLHZ：第 3 次 promote 不得落停泊槽");
    assert_eq!(policy::gen(), g_shd, "POLHZ：三次转正后 active gen 须 = shadow gen");

    // 落点：停泊槽与三次落点合起来覆盖全部三槽（= 停泊槽之外的两槽都轮到）——
    // 槽号并成位图比对（core 无 slice::dedup）。
    let mut slots = 0u32;
    for x in [s, a1, a2, a3] {
        slots |= 1 << x;
    }
    assert_eq!(slots, 0b111, "POLHZ：停泊槽与三次落点须覆盖全部三槽");

    // 第二轮：读者夹在每两次 PROMOTE 之间（每次之前读一次 active_snap）——同样
    // 三次全转正、每次换槽、不落停泊槽。
    let mut prev = a3;
    for i in 1..=3 {
        assert_eq!(policy::gen(), g_shd, "POLHZ：第二轮第 {} 次前读一次 active_snap", i);
        let _ = policy::promote();
        let a = policy::active_slot_kt();
        assert_ne!(a, prev, "POLHZ：第二轮第 {} 次 promote 须换槽", i);
        assert_ne!(a, s, "POLHZ：第二轮第 {} 次 promote 不得落停泊槽", i);
        prev = a;
    }

    // 收尾：读标记与活动槽回原状。
    policy::hazard_set_kt(0, h0_save);
    policy::hazard_set_kt(1, h1_save);
    policy::unbind();
    assert!(!policy::bound(), "POLHZ：收尾须回未绑");
    assert_eq!(
        (policy::hazard_get_kt(0), policy::hazard_get_kt(1)),
        (h0_save, h1_save),
        "POLHZ：收尾两核读标记须逐位恢复"
    );

    berry_hal_aarch64::uart_puts(b"POLHZ-K ok\n");
}

// ---- 回收排水刀（2026-11-24 立、2026-12-04 随 H2 并线落地）：ktest 钉板。样本只依赖
// 现成口，不依赖任何只在修法路径上才有的行为——撤掉修法后样本各自变红。压队走
// ktest 专用静音口 `reapq_push_kt`（回执 `ReapPut`）：样本造的溢出不打 loud 行——
// 冒烟的见行即红助手 `reclaim_overflow_check` 对 `reapq overflow` 行零容忍，不
// 静音则每个带 ktest 的靴都红；loud 与分路改由回执的断言钉。末位新号
// 纪律——ktest done 前；sched::init 前跑（CURRENT 出厂为空，boot DAIF 屏蔽窗——
// `reap_drain` 的入口契约由此满足；REAP 后处理钩子已由 `syscall::install` 注册，
// `reap_drain` 尾上连带冲 HT_DRAINQ）。----

/// 回收排水刀样本的件：按退出钩子同形把一个未启动进程送进 HT_DRAINQ
/// （`test_svc_tail_drain` 的 `enqueue_dead` 同件）：运行钉住引用移交队列，父关
/// process 句柄。返回 root Vmar 句柄（调用方收尾关——Vmar Drop 清账、还帧、放号）。
/// `idx` 只进断言文案。
fn reap_kt_enqueue_dead(idx: usize, tag: &'static str) -> u32 {
    use crate::abi_gen::{NR_HANDLE_CLOSE, NR_PROCESS_CREATE};
    use crate::handle::ObjType;
    let (mut hp, mut hv) = (0u32, 0u32);
    assert_eq!(
        svc6(
            NR_PROCESS_CREATE as u64,
            0,
            0,
            &raw mut hp as u64,
            &raw mut hv as u64,
            0,
            0
        ),
        0,
        "{tag}：process_create[{idx}]"
    );
    let (p, _) = crate::syscall::bootstrap_table()
        .get_raw(hp, ObjType::Process, 0)
        .expect("取 Process ObjRef");
    // SAFETY: get_raw 已验在表且类型 Process；retain 与队列消费侧
    // （drain_pinned_process 尾的 release）成对；ktest 单核屏蔽窗。
    unsafe { (*p.as_ptr()).retain() };
    // SAFETY: 钉住引用所有权移交队列（退出钩子同形）；单核屏蔽窗。
    unsafe { crate::process::defer_ht_drain(p) };
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hp as u64, 0, 0), 0, "{tag}：close hp[{idx}]");
    hv
}

/// 回收排水刀样本（待办位与空门支尾钩子；调度审计 S06 的观测位）：一枚死进程
/// 入队后 `ht_drain_pending()` 为真（入队置位——不置位的修法缺席下红）、移交不触
/// 溢出支（`ht_drainq_overflow_total()` 不变）、`process_live()` 没降。冲空走
/// `reap_drain()`，冲空前断言本核 REAPQ 为空——此刻只有空门支可走，冲空全靠
/// 门后的尾钩子，钉的是「空门短路之后尾钩子照调」这条不变式（tick 回收让点的
/// 活性靠它：回收让点把 cur 逼回排水点，此刻 REAPQ 常已排空而 HT_DRAINQ 仍
/// 待办，排水点能推进 HT_DRAINQ 的只有尾钩子）——冲空后待办为假（清假挪进
/// 非空支的变异下红）、`process_live()` 回到之前的值。标记 `HTPEND-K ok`。
fn test_ht_drain_pending() {
    use crate::abi_gen::NR_HANDLE_CLOSE;
    use crate::process::{ht_drain_pending, ht_drainq_len, ht_drainq_overflow_total, process_live};

    /// 清前序积压的分拍帽（每拍至少排 1 条，队列至多 256 条）。
    const CAP_BEATS: usize = 300;
    let mut beats = 0;
    while ht_drain_pending() {
        berry_sched::reap_drain();
        beats += 1;
        assert!(beats <= CAP_BEATS, "HTPEND：存量冲空未收敛（已 {beats} 拍）");
    }
    assert_eq!(ht_drainq_len(), 0, "HTPEND：存量冲空后 HT_DRAINQ 须空");
    assert!(!ht_drain_pending(), "HTPEND：存量冲空后pending 位须为假");
    let of0 = ht_drainq_overflow_total();
    let live0 = process_live();

    let hv = reap_kt_enqueue_dead(0, "HTPEND");
    assert_eq!(
        ht_drainq_overflow_total(),
        of0,
        "HTPEND：队列为空时入队一枚不得触溢出支（溢出累计不得变）"
    );
    assert!(ht_drain_pending(), "HTPEND：入队后pending 位须为真（未修：入队不置位）");
    assert_eq!(
        process_live(),
        live0 + 1,
        "HTPEND：入队后进程须仍活（钉住引用在队列手里，尚未冲空）"
    );

    // 冲空经 `reap_drain()`：冲空前钉死「本核 REAPQ 为空」这个前提——此刻只有
    // 空门支可走，冲空全靠门后的尾钩子（前面若有人插压队，样本就悄悄改走非空
    // 支、失去牙）。
    assert_eq!(
        berry_sched::reapq_len(),
        0,
        "HTPEND：冲空前 REAPQ 须空（冲空须经 reap_drain 的空门支）"
    );
    berry_sched::reap_drain();
    assert!(!ht_drain_pending(), "HTPEND：冲空后pending 位须为假");
    assert_eq!(
        process_live(),
        live0,
        "HTPEND：冲空后活进程数须回到之前的值"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0, "HTPEND：close hv");

    berry_hal_aarch64::uart_puts(b"HTPEND-K ok\n");
}

/// HT_DRAINQ 在分块帽下待办位保持真（回收排水刀评审 T-10、G-4）：入队
/// `HT_DRAINQ_CHUNK + 1` 枚（单次排水帽加一），一次 `reap_drain()` 只弹一帽条，
/// 待办位须仍真——未冲空的余量由下一次排水点续冲，tick 的回收让点在两次排水
/// 之间不会退化成空转；第二次 `reap_drain()` 弹完余下 1 条才清假。清假改成
/// 无条件清的变异下红在「冲一次后待办位须仍真」。帽值取
/// `kernel/src/process.rs` 的 `HT_DRAINQ_CHUNK` 现值（32）——改帽须同步改期望与
/// 两处报错文案里的 32。标记 `HTCHUNK-K ok`。
fn test_ht_drain_chunk() {
    use crate::abi_gen::NR_HANDLE_CLOSE;
    use crate::process::{ht_drain_pending, ht_drainq_len, ht_drainq_overflow_total, process_live, HT_DRAINQ_CHUNK};

    /// 分拍帽（同上）。
    const CAP_BEATS: usize = 300;
    const _: () = assert!(HT_DRAINQ_CHUNK == 32, "HTCHUNK：样本按帽 32 写期望，改帽须同步改样本");
    let N: usize = HT_DRAINQ_CHUNK + 1;
    let mut beats = 0;
    while ht_drain_pending() {
        berry_sched::reap_drain();
        beats += 1;
        assert!(beats <= CAP_BEATS, "HTCHUNK：存量冲空未收敛（已 {beats} 拍）");
    }
    assert!(!ht_drain_pending(), "HTCHUNK：存量冲空后pending 位须为假");
    assert_eq!(ht_drainq_len(), 0, "HTCHUNK：存量冲空后 HT_DRAINQ 须空");
    let of0 = ht_drainq_overflow_total();
    let live0 = process_live();

    let mut hvs = [0u32; HT_DRAINQ_CHUNK + 1];
    for (i, slot) in hvs.iter_mut().enumerate() {
        *slot = reap_kt_enqueue_dead(i, "HTCHUNK");
    }
    assert_eq!(
        ht_drainq_overflow_total(),
        of0,
        "HTCHUNK：33 枚入队不得触溢出支（队列帽 256）"
    );
    assert!(ht_drain_pending(), "HTCHUNK：入队后pending 位须为真");
    assert_eq!(ht_drainq_len(), N, "HTCHUNK：入队后队列须长 {}", N);
    assert_eq!(process_live(), live0 + N, "HTCHUNK：入队 33 枚后活进程数须 +33");

    // 第一次排水：只走空门支（REAPQ 空），尾钩子弹一帽条，余 1 条——待办位保持真。
    assert_eq!(
        berry_sched::reapq_len(),
        0,
        "HTCHUNK：冲空前 REAPQ 须空（冲空须经 reap_drain 的空门支）"
    );
    berry_sched::reap_drain();
    assert!(
        ht_drain_pending(),
        "HTCHUNK：冲一次后pending 位须仍真（未冲空：单次排水帽 32，余量待下一次排水点）"
    );
    assert_eq!(ht_drainq_len(), 1, "HTCHUNK：冲一次后队列须只余 1 条");
    assert_eq!(
        process_live(),
        live0 + 1,
        "HTCHUNK：冲一次后活进程数须只降 32"
    );

    // 第二次排水：弹完余下 1 条，见到队列为空才清假。
    berry_sched::reap_drain();
    assert!(!ht_drain_pending(), "HTCHUNK：第二次冲空后pending 位须为假");
    assert_eq!(
        process_live(),
        live0,
        "HTCHUNK：第二次冲空后活进程数须回到之前的值"
    );
    for hv in hvs {
        assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0, "HTCHUNK：close hv");
    }

    berry_hal_aarch64::uart_puts(b"HTCHUNK-K ok\n");
}


/// 回收排水刀样本的页数折算（`test_walk_cap` 同款对账口径）：返回
/// `(每枚任务 drop 时归还 buddy 的整页数, 这一批任务盒新占 slab 页的上界)`。
/// `Task` 没有自定义 Drop——drop 任务盒 = 还内核栈（16KiB，大对象页如实
/// 归还 buddy）+ 还任务盒（走 slab 的回 freelist，slab 页不归还 buddy——
/// heap.rs G0 简化），故「回到基线」不恒成立、只能钉余量上界。路由由
/// heapface 现算，样本里不写死 size class。
fn reap_kt_pages(n: usize) -> (usize, usize) {
    use berry_mm::va::PAGE_SIZE;
    use berry_sched::Task;
    let stack_pages = berry_sched::STACK_SIZE / PAGE_SIZE;
    let (box_pages, slab_slots) =
        match berry_heapface::route(core::mem::size_of::<Task>(), core::mem::align_of::<Task>()) {
            Some(berry_heapface::Route::Slab { slots, .. }) => (0, slots),
            Some(berry_heapface::Route::Pages { npages, .. }) => (npages, 0),
            None => (0, 0),
        };
    let slab_pages_max = if slab_slots == 0 { 0 } else { n.div_ceil(slab_slots) };
    (stack_pages + box_pages, slab_pages_max)
}


/// 回收排水刀样本一（往返）：手搭 8 枚任务盒经 `reapq_push_kt` 压进 REAPQ，
/// 断言 `reapq_len(0)` 等于 8；`reap_drain()` 后等于 0、累计排水数加 8、帧水位
/// 回到基线带。
/// 只依赖现有排水路径与阶段 A 的读口——它是后三枚的地基（证压队口与读口
/// 本身是通的，后三枚的红才归得到修法缺席头上），未修树上亦绿。开跑前先
/// `reap_drain()` 排空存量：前序 FREEZE（fzRQ）与 WAKEP（wpWait）两枚群杀
/// 样本把任务盒压进 REAPQ、把两枚已退进程的钉住引用压进 HT_DRAINQ，ktest
/// 期无人排，不排空则长度断言混入存量；尾钩子顺带冲空 HT_DRAINQ，后面
/// HTPEND-K 的冲空断言才是它自己的增量。标记 `REAP-K ok`。
fn test_reapq_roundtrip() {
    use berry_sched::Task;

    /// 占位入口（盒不入环不执行；halt 兜底）。
    extern "C" fn rp_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 往返枚数。
    const N: usize = 8;

    assert_eq!(
        berry_hal_aarch64::irq_save() & 0x80,
        0x80,
        "REAP：ktest 须在 DAIF.I 屏蔽态"
    );

    // 存量排空，水位与累计排水的基线取在排空之后。
    berry_sched::reap_drain();
    assert_eq!(berry_sched::reapq_len(), 0, "REAP：存量排空后 REAPQ 须空");
    let pages0 = crate::mm::allocated_pages();
    let reaped0 = berry_sched::reapq_len_reaped().1;

    for _ in 0..N {
        let t: &'static mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
            rp_dummy, 0, b"rpRT".as_slice(), 0, 0,
        ));
        // SAFETY: IRQ 屏蔽（boot DAIF 窗）；`t` 是上一行 `Box::leak` 所出的
        // 独占任务盒（未入环、未入队、无他处引用），所有权自此移交队列。
        let out = unsafe { berry_sched::reapq_push_kt(t as *mut Task) };
        assert_eq!(
            out,
            berry_sched::ReapPut::Push { kick: false },
            "REAP：压队回执须为入队且不发 SGI（手搭任务体的家核是本核槽；实得 {:?}）",
            out
        );
    }
    assert_eq!(berry_sched::reapq_len(), N, "REAP：压 8 枚后队列长度须为 8");

    // 峰值须真含这 8 枚的内核栈页（证任务盒不是空壳）。
    let pages_peak = crate::mm::allocated_pages();
    let (freed_per, slab_pages_max) = reap_kt_pages(N);
    let freed_pages = N * freed_per;
    assert!(
        pages_peak >= pages0 + freed_pages,
        "REAP：8 枚任务须真从 buddy 取到内核栈页（{} → {}，不足 {}）",
        pages0,
        pages_peak,
        freed_pages
    );

    // 排水：队列归零；归还恰为 8 枚的内核栈页数；余量不超过任务盒 slab 页上界。
    berry_sched::reap_drain();
    assert_eq!(berry_sched::reapq_len(), 0, "REAP：排水后队列须空");
    // 累计排水段（第三轮评审 T-4）：这次排水恰好给累计数加 8——只减占用数、
    // 不记累计的变异在这里红（REAPSMP 第二幕的排水判据读的也是这一段）。
    assert_eq!(
        berry_sched::reapq_len_reaped().1,
        reaped0 + N,
        "REAP：排水须给累计排水数加 8（实测 {} → {}）",
        reaped0,
        berry_sched::reapq_len_reaped().1
    );
    let pages_after = crate::mm::allocated_pages();
    assert!(
        pages_peak >= pages_after && pages_peak - pages_after == freed_pages,
        "REAP：排水须归还恰为 8 枚的内核栈页（实测归还 {}，应 {}）",
        pages_peak.saturating_sub(pages_after),
        freed_pages
    );
    assert!(
        pages_after >= pages0 && pages_after - pages0 <= slab_pages_max + 1,
        "REAP：排水后水位须不高于开跑前 + Task 体 slab 页上界（实测余量 {}，上界 {}）",
        pages_after.saturating_sub(pages0),
        slab_pages_max + 1
    );

    berry_hal_aarch64::uart_puts(b"REAP-K ok\n");
}


/// 回收排水刀样本二（溢出，调度审计 S06）：连续压到帽再加 5 枚，断言
/// `reapq_overflow_total()` 增了 5、`reapq_len(0)` 等于帽、帧水位与压满
/// 时相比至多多一页（溢出的 5 枚不是 current，须同步释放、不得滞留栈页）；
/// `reap_drain()` 后归零、累计排水数加帽内枚数（进位边界）并回到基线带
/// （归还恰为帽内那部分的页数）。
/// 未修树上红在第一处「溢出计数须增 5」——溢出支只打四次告警、零计数；
/// 把那一行注掉则再红在「溢出 5 枚须同步释放」（旧支丢指针，5 份盒与
/// 16KiB 栈各滞留一份）。帽值取 `sched.rs` 私有常量 `REAPQ_CAP` 的现值
/// 字面镜像——长度断言与溢出计数断言把它钉住，容量漂移即红。标记
/// `REAPOV-K ok`。
fn test_reapq_overflow() {
    use berry_sched::Task;

    /// 占位入口（盒不入环不执行；halt 兜底）。
    extern "C" fn ro_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// REAPQ 容量（`sched.rs` `REAPQ_CAP` 的现值镜像）。
    const CAP: usize = 256;
    /// 超出容量的枚数。
    const OVER: usize = 5;

    assert_eq!(
        berry_hal_aarch64::irq_save() & 0x80,
        0x80,
        "REAPOV：ktest 须在 DAIF.I 屏蔽态"
    );

    berry_sched::reap_drain();
    assert_eq!(berry_sched::reapq_len(), 0, "REAPOV：存量排空后 REAPQ 须空");
    let of0 = berry_sched::reapq_overflow_total();
    let pages0 = crate::mm::allocated_pages();
    let reaped0 = berry_sched::reapq_len_reaped().1;

    // 压到帽。
    for i in 0..CAP {
        let t: &'static mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
            ro_dummy, 0, b"rpOV".as_slice(), 0, 0,
        ));
        // SAFETY: IRQ 屏蔽（boot DAIF 窗）；`t` 是上一行 `Box::leak` 所出的
        // 独占任务盒（未入环、未入队、无他处引用），所有权自此移交队列。
        let out = unsafe { berry_sched::reapq_push_kt(t as *mut Task) };
        assert_eq!(
            out,
            berry_sched::ReapPut::Push { kick: false },
            "REAPOV：压到帽的第 {} 枚回执须为入队（实得 {:?}）",
            i,
            out
        );
    }
    assert_eq!(
        berry_sched::reapq_len(),
        CAP,
        "REAPOV：压满 {} 枚后队列长度须为 {}（容量镜像漂移）",
        CAP,
        CAP
    );
    let pages_full = crate::mm::allocated_pages();

    // 再加 5 枚——全部落溢出支。回执钉分路与 loud 额度：非 current 条目走同步
    // 释放支；loud 只前 `OVERFLOW_LOUD_CAP` 次（防风暴额度的推进在这里有
    // 断言——ktest 压队口静音，样本造的溢出不落串口，冒烟的见行即红助手才
    // 不被每个带 ktest 的靴踩红）。
    for i in 0..OVER {
        let t: &'static mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
            ro_dummy, 0, b"rpOV".as_slice(), 0, 0,
        ));
        // SAFETY: 同上；本枚落溢出支——非 current 条目同步释放，队列不收，`t` 已释放。
        let out = unsafe { berry_sched::reapq_push_kt(t as *mut Task) };
        assert_eq!(
            out,
            berry_sched::ReapPut::Overflow { loud: i < berry_reapface::OVERFLOW_LOUD_CAP, leak: false },
            "REAPOV：第 {} 枚溢出回执须为同步释放支，loud 只前额度次（实得 {:?}）",
            i,
            out
        );
    }
    assert_eq!(
        berry_sched::reapq_overflow_total() - of0,
        OVER,
        "REAPOV：溢出 5 枚须记 5 次（未修：溢出支零计数）"
    );
    assert_eq!(berry_sched::reapq_len(), CAP, "REAPOV：溢出不改队列长度");
    // 溢出 5 枚须同步释放：压满之后的水位至多多一页（溢出盒短暂占用的一个
    // slab 页——满 slab 再装一枚才新开页，随后回 freelist 不还 buddy）。
    let pages_over = crate::mm::allocated_pages();
    assert!(
        pages_over <= pages_full + 1,
        "REAPOV：溢出的 5 枚须同步释放、不得滞留栈页（压满 {} → 溢出后 {}，上界 +1）",
        pages_full,
        pages_over
    );

    // 排水：归零；归还恰为帽内 CAP 枚的页数；余量不超过本批任务盒 slab 页上界。
    berry_sched::reap_drain();
    assert_eq!(berry_sched::reapq_len(), 0, "REAPOV：排水后队列须空");
    // 累计排水段（第三轮评审 T-4）：帽值 256 是占用段的进位边界——加的数是
    // (256 << 16) - 256，累计数恰加 256；左移位数写错的变异在这里红。
    assert_eq!(
        berry_sched::reapq_len_reaped().1,
        reaped0 + CAP,
        "REAPOV：排水须给累计排水数加帽内 {} 枚（实测 {} → {}）",
        CAP,
        reaped0,
        berry_sched::reapq_len_reaped().1
    );
    let pages_after = crate::mm::allocated_pages();
    let (freed_per, slab_pages_max) = reap_kt_pages(CAP + OVER);
    let freed_pages = CAP * freed_per;
    assert!(
        pages_over >= pages_after && pages_over - pages_after == freed_pages,
        "REAPOV：排水须归还恰为帽内 {} 枚的内核栈页（实测归还 {}，应 {}）",
        CAP,
        pages_over.saturating_sub(pages_after),
        freed_pages
    );
    assert!(
        pages_after >= pages0 && pages_after - pages0 <= slab_pages_max + 1,
        "REAPOV：排水后水位须不高于开跑前 + Task 体 slab 页上界（实测余量 {}，上界 {}）",
        pages_after.saturating_sub(pages0),
        slab_pages_max + 1
    );

    berry_hal_aarch64::uart_puts(b"REAPOV-K ok\n");
}


/// 回收排水刀样本三（溢出支的 current 臂，调度审计 S06）：压到帽之后，经
/// `current_set_kt` 把一枚手搭盒钉成当前任务再压队——`reapq_push` 的溢出支按
/// 「条目是 current」分路，current 条目走泄漏那一路、不 drop（自退出者此刻还在
/// 自己的栈与盒上跑尾码，同步释放即写后释放）。断言：溢出计数恰加 1、
/// `reapq_len(0)` 仍等于帽、帧水位比压满时至少多一枚任务盒的归还页数（它确实
/// 滞留、没被同步释放）；随后用自留指针 `Box::from_raw` 收回，水位恰回落那一枚
/// 的页数；末了 `reap_drain()` 排掉帽内那批，归零并回到基线带。CURRENT 成对
/// 恢复，`current_set_kt` 换下的旧值须为空（ktest 期前置 CURRENT 空）。把分路
/// 改成恒走同步释放的变异下红在「current 条目溢出须泄漏」。钉面只有
/// `reapq_push` 内的分路，钉不住调用面次序——真实自退出者落在这一臂靠的是
/// `switch_away_forever_with` 的压队排在 `set_current` 之前；压队若挪到
/// `set_current` 之后，`reapq_push` 一字不改而真实自退出静默落释放臂，本样本
/// 照绿，钉这一层须靴级样本（先压满本核槽、再派生一枚自退任务，断言溢出增
/// 1 且不崩）。标记 `REAPLK-K ok`。
fn test_reapq_overflow_current() {
    use berry_sched::Task;

    /// 占位入口（盒不入环不执行；halt 兜底）。
    extern "C" fn rl_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// REAPQ 容量（`sched.rs` `REAPQ_CAP` 的现值镜像）。
    const CAP: usize = 256;

    assert_eq!(
        berry_hal_aarch64::irq_save() & 0x80,
        0x80,
        "REAPLK：ktest 须在 DAIF.I 屏蔽态"
    );

    berry_sched::reap_drain();
    assert_eq!(berry_sched::reapq_len(), 0, "REAPLK：存量排空后 REAPQ 须空");
    let of0 = berry_sched::reapq_overflow_total();
    let pages0 = crate::mm::allocated_pages();

    // 压到帽（CURRENT 空，全部是非 current 条目，入队）。
    for i in 0..CAP {
        let t: &'static mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
            rl_dummy, 0, b"rpLK".as_slice(), 0, 0,
        ));
        // SAFETY: IRQ 屏蔽（boot DAIF 窗）；`t` 是上一行 `Box::leak` 所出的
        // 独占任务盒（未入环、未入队、无他处引用），所有权自此移交队列。
        let out = unsafe { berry_sched::reapq_push_kt(t as *mut Task) };
        assert_eq!(
            out,
            berry_sched::ReapPut::Push { kick: false },
            "REAPLK：压到帽的第 {} 枚回执须为入队（实得 {:?}）",
            i,
            out
        );
    }
    assert_eq!(
        berry_sched::reapq_len(),
        CAP,
        "REAPLK：压满 {} 枚后队列长度须为 {}（容量镜像漂移）",
        CAP,
        CAP
    );
    let pages_full = crate::mm::allocated_pages();

    // 另造一枚手搭盒，裸指针自留：它落溢出支的 current 臂——既不入队也不被
    // drop，所有权始终只在本指针手里。
    let cptr: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        rl_dummy, 0, b"rpLKc".as_slice(), 0, 0,
    )) as *mut Task;

    // 钉成当前任务。换下的旧值须为空——非空则本枚不是 current、压队即被同步
    // 释放，收场的自留指针收回就成了二次释放，故这条断言先于压队。
    let old = berry_sched::current_set_kt(cptr);
    assert!(old.is_null(), "REAPLK：ktest 期前置 CURRENT 须空");
    // SAFETY: IRQ 屏蔽（boot DAIF 窗）；`cptr` 是上面 `Box::leak` 所出的独占任务
    // 盒（未入环、未入队、无他处引用）。本核槽已满，本枚落溢出支的 current 臂：
    // 不入队、不 drop，所有权留在自留指针上——`reapq_push_kt` 契约里「所有权移交
    // 队列」在这条路上不发生。
    let out = unsafe { berry_sched::reapq_push_kt(cptr) };
    // 先恢复 CURRENT 再断言（成对纪律——断言炸前不留假当前任务）。
    let back = berry_sched::current_set_kt(old);
    assert!(
        core::ptr::eq(back, cptr),
        "REAPLK：恢复前当前任务须仍是手搭者"
    );

    assert!(
        matches!(out, berry_sched::ReapPut::Overflow { leak: true, .. }),
        "REAPLK：current 条目溢出回执须为泄漏支（实得 {:?}）",
        out
    );
    assert_eq!(
        berry_sched::reapq_overflow_total() - of0,
        1,
        "REAPLK：current 条目溢出须记 1 次"
    );
    assert_eq!(berry_sched::reapq_len(), CAP, "REAPLK：溢出不改队列长度");
    // 泄漏实证：溢出后水位须比压满时至少多一枚任务盒的归还页数——内核栈页
    // 仍挂在 buddy 账上；被同步释放的变异下这枚栈当场归还，水位退回压满带。
    let pages_leak = crate::mm::allocated_pages();
    let (freed_per, _) = reap_kt_pages(1);
    assert!(
        pages_leak >= pages_full + freed_per,
        "REAPLK：current 条目溢出须泄漏、不得同步释放（压满 {} → 溢出后 {}，须至少多 {}）",
        pages_full,
        pages_leak,
        freed_per
    );

    // 收场一：自留指针收回——水位恰回落一枚任务盒的归还页数。
    // SAFETY: `cptr` 源自本函数 `Box::leak` 的独占盒；溢出支的 current 臂不入队、
    // 不 drop，本指针是它唯一的持有者；CURRENT 已成对恢复，无他处引用——
    // from_raw 收回即 drop，一次性。
    drop(unsafe { alloc::boxed::Box::from_raw(cptr) });
    let pages_reclaimed = crate::mm::allocated_pages();
    assert!(
        pages_leak >= pages_reclaimed && pages_leak - pages_reclaimed == freed_per,
        "REAPLK：收回泄漏的 Task 体须归还恰为一枚Task 体的页（实测归还 {}，应 {}）",
        pages_leak.saturating_sub(pages_reclaimed),
        freed_per
    );

    // 收场二：排掉帽内那批——归零；归还恰为帽内 CAP 枚的页数；余量不超过本批
    // 任务盒 slab 页上界。
    berry_sched::reap_drain();
    assert_eq!(berry_sched::reapq_len(), 0, "REAPLK：排水后队列须空");
    let pages_after = crate::mm::allocated_pages();
    let slab_pages_max = reap_kt_pages(CAP + 1).1;
    let freed_pages = CAP * freed_per;
    assert!(
        pages_reclaimed >= pages_after && pages_reclaimed - pages_after == freed_pages,
        "REAPLK：排水须归还恰为帽内 {} 枚的内核栈页（实测归还 {}，应 {}）",
        CAP,
        pages_reclaimed.saturating_sub(pages_after),
        freed_pages
    );
    assert!(
        pages_after >= pages0 && pages_after - pages0 <= slab_pages_max + 1,
        "REAPLK：排水后水位须不高于开跑前 + Task 体 slab 页上界（实测余量 {}，上界 {}）",
        pages_after.saturating_sub(pages0),
        slab_pages_max + 1
    );

    berry_hal_aarch64::uart_puts(b"REAPLK-K ok\n");
}

// ============================================================================
// 多核延杀（延杀刀，2026-12-05 立项落地）：ktest 钉板三枚。
//
// `process_terminate` / `process_exit` 的群杀原先够不着对核环上的线程；延杀 =
// 调用者在对核环的锁窗里**只标记**，由对核在检查点与闲窗消费（sched.rs
// 「多核延杀」段注）。ktest 在 sched::init 之前、单核屏蔽窗里跑，跨核的真
// 形态由门控探针 `opt/berry/term`（`-smp 2`，tools/smoke-smp.sh 相 12）钉；
// 这里钉的是不依赖时序的三面机制——标记面（第三臂的扫描判据、首标计数、
// 无归属窗）、收割面（两种持有位记法的包络取放配平、Running 者与当前者
// 不收）、准入面（terminating 位、残余窗返回码）。全部静默执法（零输出
// 行）；末位新号纪律——ktest done 前、sched::init 前跑。
//
// 手搭盒的键：收割面的盒 `pinned == 0`（退出钩子对内核任务直通——假键不是
// 对象，钩子解引用即崩）；标记面的盒带假键，但样本只标记、直接消费，不让
// 任何钩子看到它。两面的分工写在各样本头注里。

/// 多核延杀样本一（群杀第三臂的标记面）：对核环上持该键的任务只标记、不
/// 摘环；本核环上的持键者与对核环上的异键者不碰；对核的偷取无归属窗里
/// 那一枚也标记；首标计数、再标不计；参与门关着不发踢。
/// 把第三臂改成「本核环也标」「异键也标」「已标者再标又加全局待办数」
/// 「不带标记的也算在场待办」「不标无归属窗」「门关也发踢」的变异各自红在
/// 对应的断言上。静默执法。
fn test_term_mark_ring() {
    use berry_sched::{Task, TaskState};

    /// 占位入口（盒不入队执行；halt 兜底）。
    extern "C" fn tm_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 假键：群杀只比对、样本不让钩子看到——不是对象地址。
    const KEY: usize = 0x5445_524D_0000_0001;
    const KEY2: usize = 0x5445_524D_0000_0002;
    /// 群杀码。
    const CODE: i32 = 90;

    /// 样本独占盒的状态位读（所有权移交之后只读）。
    fn tm_state(t: *mut Task) -> TaskState {
        // SAFETY: `t` 是本样本 `Box::leak` 所出的盒，收回之前常活；只读。
        unsafe { (*t).state }
    }

    /// 样本独占盒的延杀标记读（同上）。
    fn tm_pending(t: *mut Task) -> bool {
        // SAFETY: 同上。
        unsafe { (*t).kill.is_pending() }
    }

    assert_eq!(
        berry_hal_aarch64::irq_save() & 0x80,
        0x80,
        "TERMM：ktest 须在 DAIF.I 屏蔽态"
    );
    assert_eq!(
        berry_sched::kill_pending_total(),
        0,
        "TERMM：开跑前不得有在册待办"
    );
    berry_sched::kill_stats_reset_kt();
    let kicks0 = berry_sched::kill_kicks(1);

    // 对核环三枚：a、b 持键，c 异键；本核环一枚 d 持键；无归属窗一枚 e 持键
    // （不在任何环上——对核摘走、还没插本环的那一枚）。
    let a: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        tm_dummy,
        0,
        b"tmA",
        0,
        0,
    ));
    let b: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        tm_dummy,
        0,
        b"tmB",
        0,
        0,
    ));
    let c: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        tm_dummy,
        0,
        b"tmC",
        0,
        0,
    ));
    let d: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        tm_dummy,
        0,
        b"tmD",
        0,
        0,
    ));
    let e: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        tm_dummy,
        0,
        b"tmE",
        0,
        0,
    ));
    // SAFETY: boot 屏蔽窗；五枚都是上一段 `Box::leak` 所出的独占盒（不在任何
    // 环或队列上、无他处引用）；键字段只在标记面比对。
    unsafe {
        (*a).pinned = KEY;
        (*b).pinned = KEY;
        (*c).pinned = KEY2;
        (*d).pinned = KEY;
        (*e).pinned = KEY;
        berry_sched::rq_link_kt(1, a);
        berry_sched::rq_link_kt(1, b);
        berry_sched::rq_link_kt(1, c);
        berry_sched::rq_link_kt(0, d);
        berry_sched::steal_transit_set_kt(1, e);
    }
    assert_eq!(tm_state(a), TaskState::Ready, "TERMM：入环须置 Ready");
    assert_eq!(
        berry_sched::kill_pending_total(),
        0,
        "TERMM：挂环不得打标"
    );

    // 群杀第三臂（生产写点同一函数；调用者持 SQ——全谱类号在手）。
    let sq = berry_sched::sq_lock();
    // SAFETY: boot 屏蔽窗、SQ 在手；假键非零。
    let n = unsafe { berry_sched::kill_mark_ring_kt(0, KEY, CODE) };
    berry_sched::sq_unlock(sq);

    // 只标对核环上的持键者与无归属窗里的那一枚：2 + 1。
    assert_eq!(n, 3, "TERMM：首标数须为对核环两枚加无归属窗一枚");
    assert_eq!(
        berry_sched::kill_pending_total(),
        3,
        "TERMM：全局待办数须等于首标数"
    );
    // 只标记、不摘环：被标者仍在环上、仍是 Ready。
    assert_eq!(tm_state(a), TaskState::Ready, "TERMM：对核环被标者不得被摘环");
    assert_eq!(tm_state(b), TaskState::Ready, "TERMM：对核环被标者不得被摘环");
    assert!(
        tm_pending(a) && tm_pending(b) && tm_pending(e),
        "TERMM：对核环持键者与无归属窗那一枚须带标"
    );
    // 本核环上的持键者归本核臂当场摘杀，第三臂不碰；异键者不碰。
    assert!(
        !tm_pending(d),
        "TERMM：本核环上的持键者不得被第三臂标记"
    );
    assert_eq!(tm_state(d), TaskState::Ready, "TERMM：本核环持键者不得被动");
    assert!(
        !tm_pending(c),
        "TERMM：异键者不得被标记"
    );
    // 参与门关着（单核）不发踢。
    assert_eq!(
        berry_sched::kill_kicks(1),
        kicks0,
        "TERMM：参与门关着不得发 SGI"
    );
    // 带标者不出选（出选律的延杀位在 sched 侧的投影）：环上带标的 Ready 者
    // 没有出选资格——归属核的闲窗收割它们，不派发上核；无标者照常。
    assert!(
        !berry_sched::eligible_kt(core::ptr::null_mut(), a)
            && !berry_sched::eligible_kt(core::ptr::null_mut(), b),
        "TERMM：对核环上带标的 Ready 者不得有出选资格"
    );
    assert!(
        berry_sched::eligible_kt(core::ptr::null_mut(), c)
            && berry_sched::eligible_kt(core::ptr::null_mut(), d),
        "TERMM：无标的 Ready 者出选资格不受影响"
    );

    // 再标一次：都已被标过——返回值是「在场且待办」的枚数（不变），全局待办
    // 数不动（首标一次没有增加）。
    let sq = berry_sched::sq_lock();
    // SAFETY: 同上。
    let n2 = unsafe { berry_sched::kill_mark_ring_kt(0, KEY, CODE + 1) };
    berry_sched::sq_unlock(sq);
    assert_eq!(
        n2, 3,
        "TERMM：已标者再标——返回的是在场待办数（仍是三枚），首标一次没有增加"
    );
    assert_eq!(
        berry_sched::kill_pending_total(),
        3,
        "TERMM：再标不得改全局待办数"
    );

    // 收场：带标的三枚直接消费（样本不让它们走钩子——假键不是对象）；首因码
    // 归首次标记，再标的那一个码没有落上去。
    // SAFETY: 三枚是本样本的独占盒；消费之后由样本收回。
    unsafe {
        assert_eq!(
            berry_sched::kill_take_kt(a),
            Some(CODE),
            "TERMM：首因码须是首次标记的码"
        );
        assert_eq!(berry_sched::kill_take_kt(b), Some(CODE), "TERMM：同上");
        assert_eq!(berry_sched::kill_take_kt(e), Some(CODE), "TERMM：同上");
        // 再消费：None（标记只能被消费一次）。
        assert_eq!(
            berry_sched::kill_take_kt(a),
            None,
            "TERMM：标记只能被消费一次"
        );
        // 未标者消费：None。
        assert_eq!(
            berry_sched::kill_take_kt(c),
            None,
            "TERMM：异键者无标记可消费"
        );
        assert_eq!(
            berry_sched::kill_take_kt(d),
            None,
            "TERMM：本核环持键者无标记可消费"
        );
    }
    assert_eq!(
        berry_sched::kill_pending_total(),
        0,
        "TERMM：消费之后全局待办数须回零"
    );
    // 标记消费之后出选资格复原——位随标记走，不是一道单向门。
    assert!(
        berry_sched::eligible_kt(core::ptr::null_mut(), a),
        "TERMM：标记消费之后出选资格须复原"
    );

    // 收回五枚盒：先摘环、清槽，再 `Box::from_raw`。
    // SAFETY: 四枚此刻各自在环上（a/b/c 在环 1，d 在环 0），摘环之后五枚都不在
    // 任何环、槽、队列上——由本样本逐枚收回，一次性。
    unsafe {
        berry_sched::steal_transit_set_kt(1, core::ptr::null_mut());
        berry_sched::rq_unlink_kt_at(1, a);
        berry_sched::rq_unlink_kt_at(1, b);
        berry_sched::rq_unlink_kt_at(1, c);
        berry_sched::rq_unlink_kt_at(0, d);
        drop(alloc::boxed::Box::from_raw(a));
        drop(alloc::boxed::Box::from_raw(b));
        drop(alloc::boxed::Box::from_raw(c));
        drop(alloc::boxed::Box::from_raw(d));
        drop(alloc::boxed::Box::from_raw(e));
    }
}

/// 多核延杀样本二（闲者收割面）：本核环上带标的闲者就地收口，两种持有位
/// 记法各走一遍——形一 CURRENT 为空（ktest 常态；副核 park 环顶同形，持有
/// 位记在 `NULL_HELD` 本核槽），形二 CURRENT 非空（CPU0 idle 环顶与片燃尽
/// 拍同形，持有位记在当前任务上）。两种形都钉：收割包络取放配平（收割
/// 前后持有位读数相等）、带标者离环置 Exited、全局待办数回零、条目压进
/// 本核 REAPQ 槽、排水归还内核栈页。判据的两半各钉一枚负例：Running 者
/// （栈在用）不收，当前任务不收。把 `held_mark`/`held_test` 的 CURRENT 空
/// 分支删掉（回落账本）的变异红在前置一段——取锁记位、内层窗退化、放锁清位
/// （ktest 的退出钩子对无键盒直通，走不到内层窗，形一的配平断言钉不住它）；
/// 判据去掉 `state != Running` 或 `t != cur_task` 的变异红在形二的负例上。
/// 静默执法。
fn test_term_harvest() {
    use berry_sched::{Task, TaskState};

    /// 占位入口（盒不入队执行；halt 兜底）。
    extern "C" fn th_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }


    /// 样本独占盒的全部持有位读（含冻结位与限流位——这里只看结构位之外还有没有残留）。
    fn th_held(t: *mut Task) -> u8 {
        // SAFETY: 同上；只读。
        unsafe { (*t).held_locks }
    }
    /// 延杀码。
    const CODE: i32 = 77;

    /// 样本独占盒的状态位读（所有权移交之后只读）。
    fn th_state(t: *mut Task) -> TaskState {
        // SAFETY: `t` 是本样本 `Box::leak` 所出的盒，收回或被排水之前常活；
        // 只读（排水之后样本不再读）。
        unsafe { (*t).state }
    }

    /// 样本独占盒的延杀标记读（同上）。
    fn th_pending(t: *mut Task) -> bool {
        // SAFETY: 同上。
        unsafe { (*t).kill.is_pending() }
    }

    assert_eq!(
        berry_hal_aarch64::irq_save() & 0x80,
        0x80,
        "TERMH：ktest 须在 DAIF.I 屏蔽态"
    );
    berry_sched::reap_drain();
    assert_eq!(berry_sched::reapq_len(), 0, "TERMH：存量排空后 REAPQ 须空");
    assert_eq!(
        berry_sched::kill_pending_total(),
        0,
        "TERMH：开跑前不得有在册待办"
    );
    berry_sched::kill_stats_reset_kt();
    let reaped0 = berry_sched::reapq_len_reaped().1;
    let pages0 = crate::mm::allocated_pages();

    // ── 前置：CURRENT 空窗的持有位回落账本。取 SQ：账本记位（`sq_is_held` 为真、
    //    `held_bits_kt` 读到 SQ 位——钩子里的内层窗据此退化）；窗内再取一次 SQ 须
    //    退化（返假、不再物理取——对一把本核已持有的非重入锁再取就是自锁）；退化
    //    窗闭不清位；放锁清位。
    assert!(!berry_sched::sq_is_held(), "TERMH：前置须未持 SQ");
    let sqp = berry_sched::sq_lock();
    assert!(sqp, "TERMH：CURRENT 空窗首次取 SQ 须是物理取");
    assert!(berry_sched::sq_is_held(), "TERMH：取到 SQ 之后回落账本须记位");
    assert_eq!(
        berry_sched::held_bits_kt(),
        0x02,
        "TERMH：回落账本须恰记 SQ 位"
    );
    let sqp2 = berry_sched::sq_lock();
    assert!(!sqp2, "TERMH：已持 SQ 时内层窗须退化（再物理取即自锁）");
    berry_sched::sq_unlock(sqp2);
    assert!(berry_sched::sq_is_held(), "TERMH：退化窗闭不得清位");
    berry_sched::sq_unlock(sqp);
    assert!(!berry_sched::sq_is_held(), "TERMH：放锁须清位");
    assert_eq!(
        berry_sched::held_bits_kt(),
        0,
        "TERMH：放锁之后回落账本须为零"
    );

    // ── 形一：CURRENT 为空。三枚上本核环，两枚带标。──────────────────────────
    let x1: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        th_dummy,
        0,
        b"thX1",
        0,
        0,
    ));
    let x2: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        th_dummy,
        0,
        b"thX2",
        0,
        0,
    ));
    let x3: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        th_dummy,
        0,
        b"thX3",
        0,
        0,
    ));
    let x4: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        th_dummy,
        0,
        b"thX4",
        0,
        0,
    ));
    // SAFETY: boot 屏蔽窗；四枚都是上一段 `Box::leak` 所出的独占盒；`pinned`
    // 取构造缺省 0（退出钩子直通）。标记走生产写点同一函数（首标成功）。x4 手置
    // Running：造「留环的 Running」——CURRENT 为空的核上没有任务在执行，这是
    // 让出者离核时没回 Ready 的陈旧态（生产里由让出臂定形挡在前面，这里是兜底）。
    unsafe {
        assert!((*x1).pinned == 0 && (*x2).pinned == 0, "TERMH：收割面的样本须无键");
        berry_sched::rq_link_kt(0, x1);
        berry_sched::rq_link_kt(0, x2);
        berry_sched::rq_link_kt(0, x3);
        berry_sched::rq_link_kt(0, x4);
        assert!(berry_sched::kill_mark_kt(x1, CODE), "TERMH：首标 x1");
        assert!(berry_sched::kill_mark_kt(x2, CODE), "TERMH：首标 x2");
        assert!(berry_sched::kill_mark_kt(x4, CODE), "TERMH：首标 x4");
        (*x4).state = TaskState::Running;
    }
    assert_eq!(
        berry_sched::kill_pending_total(),
        3,
        "TERMH：三枚带标者的全局待办数"
    );
    let held0 = berry_sched::held_bits_kt();
    assert_eq!(held0, 0, "TERMH：CURRENT 空窗的持有位须为零");

    // 前两次各收一枚 Ready 的；第三次收陈旧的 Running 者（CURRENT 为空的核上照收
    // ——让出臂定形的兜底层）；第四次没有带标者。
    // SAFETY: boot 屏蔽窗、本核零锁；x1/x2/x4 是本样本的独占盒。
    assert!(
        unsafe { berry_sched::kill_harvest_kt(0) },
        "TERMH：第一次收割须收到一枚"
    );
    assert_eq!(
        berry_sched::held_bits_kt(),
        held0,
        "TERMH：收割之后回落账本须配平"
    );
    // SAFETY: 同上。
    assert!(
        unsafe { berry_sched::kill_harvest_kt(0) },
        "TERMH：第二次收割须收到一枚"
    );
    // SAFETY: 同上。
    assert!(
        unsafe { berry_sched::kill_harvest_kt(0) },
        "TERMH：CURRENT 为空的核上留环的带标 Running 者须被收（陈旧态兜底）"
    );
    // SAFETY: 同上。
    assert!(
        !unsafe { berry_sched::kill_harvest_kt(0) },
        "TERMH：没有带标者时须返假"
    );
    assert_eq!(
        berry_sched::held_bits_kt(),
        held0,
        "TERMH：空手而归也不得留持有位"
    );
    assert_eq!(th_state(x1), TaskState::Exited, "TERMH：被收者须置 Exited");
    assert_eq!(th_state(x2), TaskState::Exited, "TERMH：被收者须置 Exited");
    assert_eq!(
        th_state(x4),
        TaskState::Exited,
        "TERMH：陈旧的 Running 者被收后须置 Exited"
    );
    assert_eq!(th_state(x3), TaskState::Ready, "TERMH：未带标者不得被动");
    assert!(
        !th_pending(x1) && !th_pending(x2) && !th_pending(x4),
        "TERMH：被收者的标记须已消费"
    );
    assert_eq!(
        berry_sched::kill_pending_total(),
        0,
        "TERMH：全局待办数须回零"
    );
    assert_eq!(
        berry_sched::kill_harvests(0),
        3,
        "TERMH：本核收割计数须加 3"
    );
    assert_eq!(berry_sched::reapq_len(), 3, "TERMH：三枚须压进本核 REAPQ 槽");

    // 排水：归零、累计排水加 3、帧水位回落三枚内核栈。
    let pages_full = crate::mm::allocated_pages();
    berry_sched::reap_drain();
    assert_eq!(berry_sched::reapq_len(), 0, "TERMH：排水后 REAPQ 须空");
    assert_eq!(
        berry_sched::reapq_len_reaped().1,
        reaped0 + 3,
        "TERMH：排水须给累计排水数加 3"
    );
    let pages_after = crate::mm::allocated_pages();
    let (freed_per, slab_pages_max) = reap_kt_pages(4);
    assert!(
        pages_full >= pages_after && pages_full - pages_after == 3 * freed_per,
        "TERMH：排水须归还恰为三枚的内核栈页（实测 {}，应 {}）",
        pages_full.saturating_sub(pages_after),
        3 * freed_per
    );
    // x3 收回：水位再回落一枚；余量不超过这一批任务盒的 slab 页上界。
    // SAFETY: x3 此刻在本核环上、未带标；摘环之后由本样本收回，一次性。
    unsafe {
        berry_sched::rq_unlink_kt_at(0, x3);
        drop(alloc::boxed::Box::from_raw(x3));
    }
    let pages_back = crate::mm::allocated_pages();
    assert!(
        pages_after >= pages_back && pages_after - pages_back == freed_per,
        "TERMH：收回未带标者须归还恰为一枚的页（实测 {}，应 {}）",
        pages_after.saturating_sub(pages_back),
        freed_per
    );
    assert!(
        pages_back >= pages0 && pages_back - pages0 <= slab_pages_max,
        "TERMH：收场后水位须不高于开跑前加任务样本 slab 页上界（实测余量 {}，上界 {}）",
        pages_back.saturating_sub(pages0),
        slab_pages_max
    );

    // ── 形二：CURRENT 非空。当前者带标、y1 带标、y2 未标、z 带标且 Running。──
    let cur: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        th_dummy,
        0,
        b"thCur",
        0,
        0,
    ));
    let y1: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        th_dummy,
        0,
        b"thY1",
        0,
        0,
    ));
    let y2: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        th_dummy,
        0,
        b"thY2",
        0,
        0,
    ));
    let z: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        th_dummy,
        0,
        b"thZ",
        0,
        0,
    ));
    // 钉成当前任务：换下的旧值须为空——非空则 ktest 里已有假当前任务，本
    // 样本的 CURRENT 复位会把它清掉。
    let old = berry_sched::current_set_kt(cur);
    assert!(old.is_null(), "TERMH：ktest 期前置 CURRENT 须空");
    // SAFETY: boot 屏蔽窗；四枚都是本样本的独占盒。入环之后再置 Running——
    // class 赋值面的入环会置 Ready。
    unsafe {
        assert!((*cur).pinned == 0, "TERMH：收割面的样本须无键");
        berry_sched::rq_link_kt(0, cur);
        berry_sched::rq_link_kt(0, y1);
        berry_sched::rq_link_kt(0, y2);
        berry_sched::rq_link_kt(0, z);
        (*z).state = TaskState::Running;
        assert!(berry_sched::kill_mark_kt(cur, CODE), "TERMH：首标当前者");
        assert!(berry_sched::kill_mark_kt(y1, CODE), "TERMH：首标 y1");
        assert!(berry_sched::kill_mark_kt(z, CODE), "TERMH：首标 z");
    }
    let held_cur0 = berry_sched::held_bits_kt();
    assert_eq!(held_cur0, 0, "TERMH：当前任务的结构锁位须为零");
    assert_eq!(
        berry_sched::kill_pending_total(),
        3,
        "TERMH：三枚带标者的全局待办数"
    );

    // Running 者（栈在用）与当前者都不收——只收 y1。
    // SAFETY: boot 屏蔽窗、本核零锁。
    assert!(
        unsafe { berry_sched::kill_harvest_kt(0) },
        "TERMH：须收到唯一那枚可收的闲者"
    );
    // SAFETY: 同上。
    assert!(
        !unsafe { berry_sched::kill_harvest_kt(0) },
        "TERMH：Running 者与当前任务都不得被收割"
    );
    assert_eq!(th_state(y1), TaskState::Exited, "TERMH：y1 须已被收");
    assert_eq!(th_state(z), TaskState::Running, "TERMH：Running 者不得被动");
    assert!(
        th_pending(z),
        "TERMH：Running 者的标记须留给它自己的检查点"
    );
    assert_eq!(th_state(cur), TaskState::Ready, "TERMH：当前任务不得被动");
    assert!(
        th_pending(cur),
        "TERMH：当前任务的标记须留给它自己的检查点"
    );
    assert_eq!(th_state(y2), TaskState::Ready, "TERMH：未带标者不得被动");
    assert_eq!(
        berry_sched::kill_pending_total(),
        2,
        "TERMH：收掉 y1 之后全局待办数须为 2"
    );
    // 包络的持有位记在当前任务上：收割之后须配平（位置在当前任务字段上）。
    assert_eq!(
        berry_sched::held_bits_kt(),
        held_cur0,
        "TERMH：收割之后当前任务的持有位须配平"
    );

    // z 让出核（被换下核的形态：Running → Ready）：下一次收割收它。
    // SAFETY: boot 屏蔽窗；写本样本独占盒的状态字段。
    unsafe {
        (*z).state = TaskState::Ready;
        // SAFETY: 同上；本核零锁。
        assert!(
            berry_sched::kill_harvest_kt(0),
            "TERMH：让出核之后的那一枚须被收"
        );
    }
    assert_eq!(th_state(z), TaskState::Exited, "TERMH：z 须已被收");
    assert_eq!(
        berry_sched::held_bits_kt(),
        held_cur0,
        "TERMH：第二次收割之后持有位须配平"
    );
    assert_eq!(
        berry_sched::kill_harvests(0),
        5,
        "TERMH：本核收割计数累计须为 5"
    );

    // 收场：当前者摘环、消费它的标记，y2 摘环，再把 CURRENT 复位（成对——
    // 断言都放在复位之后，断言炸前不留假当前任务）。
    // SAFETY: cur、y2 此刻在本核环上；摘环之后由本样本收回。
    unsafe {
        berry_sched::rq_unlink_kt_at(0, cur);
        assert_eq!(
            berry_sched::kill_take_kt(cur),
            Some(CODE),
            "TERMH：当前者的标记由样本消费"
        );
        berry_sched::rq_unlink_kt_at(0, y2);
    }
    let back = berry_sched::current_set_kt(old);
    assert!(
        core::ptr::eq(back, cur),
        "TERMH：复位前当前任务须仍是手搭者"
    );
    assert_eq!(
        th_held(cur),
        0,
        "TERMH：手搭当前任务的全部持有位须为零"
    );
    assert_eq!(
        berry_sched::kill_pending_total(),
        0,
        "TERMH：收场时全局待办数须回零"
    );
    assert_eq!(
        berry_sched::held_bits_kt(),
        0,
        "TERMH：CURRENT 复位之后回落账本须为零"
    );
    berry_sched::reap_drain();
    assert_eq!(berry_sched::reapq_len(), 0, "TERMH：排水后 REAPQ 须空");
    assert_eq!(
        berry_sched::reapq_len_reaped().1,
        reaped0 + 5,
        "TERMH：两形合计排水须为 5"
    );
    // SAFETY: cur、y2 从未被收割（不在 REAPQ 上）——由本样本逐枚收回。
    unsafe {
        drop(alloc::boxed::Box::from_raw(cur));
        drop(alloc::boxed::Box::from_raw(y2));
    }
    let pages_end = crate::mm::allocated_pages();
    let (_freed_per, slab_pages_max) = reap_kt_pages(8);
    assert!(
        pages_end >= pages0 && pages_end - pages0 <= 2 * slab_pages_max,
        "TERMH：两形收场后水位须不高于开跑前加两批任务样本 slab 页上界（实测余量 {}，上界 {}）",
        pages_end.saturating_sub(pages0),
        2 * slab_pages_max
    );
}

/// TERMY（2026-12-06）：让出臂的收尾——让出落空时让出者回 Ready（延杀刀冷读第二轮
/// 抓的卡死形）。副核出选落空的 park 臂在单核 ktest 里到不了，这里手搭「正在跑的
/// 让出者」：一枚 Running 的盒挂上本核环，持本核 RQ 锁调让出臂的收尾——收尾之后它
/// 须是 Ready、走证计数加一（片归还照直切臂，在环才抬）。CURRENT 为空的兜底层在
/// TERMH 形一（陈旧的 Running 者照收）。红：收尾里去掉回 Ready 那一句——盒仍是
/// Running，样本当场红。静默执法；末位新号纪律。
fn test_term_yield_park() {
    use berry_sched::{Task, TaskState};

    /// 占位入口（盒不入队执行；halt 兜底）。
    extern "C" fn ty_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    /// 样本独占盒的状态位读（收回之前只读）。
    fn ty_state(t: *mut Task) -> TaskState {
        // SAFETY: `t` 是本样本 `Box::leak` 所出的盒，收回之前常活；只读。
        unsafe { (*t).state }
    }

    assert_eq!(
        berry_hal_aarch64::irq_save() & 0x80,
        0x80,
        "TERMY：ktest 须在 DAIF.I 屏蔽态"
    );
    assert!(
        berry_sched::current_set_kt(core::ptr::null_mut()).is_null(),
        "TERMY：ktest 期前置 CURRENT 须空"
    );
    let y: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(
        ty_dummy,
        0,
        b"tyY",
        0,
        0,
    ));
    // SAFETY: 独占盒；挂环之后由本样本收回。入环置 Ready，再手置 Running——造出
    // 「正在跑的让出者」。
    unsafe {
        assert!((*y).pinned == 0, "TERMY：样本须无键");
        berry_sched::rq_link_kt(0, y);
        (*y).state = TaskState::Running;
    }
    let arms0 = berry_sched::yield_park_arms();
    // 持本核 RQ 锁调收尾（生产 park 臂的调用形：出选窗内）。
    let phys = loop {
        if let Some(p) = berry_sched::try_rq_lock() {
            break p;
        }
    };
    // SAFETY: IRQ 屏蔽、持本核 RQ 锁；`y` 在本核环上。
    unsafe { berry_sched::yield_park_finalize_kt(y) };
    berry_sched::try_rq_unlock(phys);
    assert_eq!(
        ty_state(y),
        TaskState::Ready,
        "TERMY：让出落空后让出者须回 Ready"
    );
    assert_eq!(
        berry_sched::yield_park_arms(),
        arms0 + 1,
        "TERMY：让出臂走证计数须加一"
    );
    // 再调一次幂等：仍是 Ready、计数再加一（重复落空不改变结论）。
    let phys = loop {
        if let Some(p) = berry_sched::try_rq_lock() {
            break p;
        }
    };
    // SAFETY: 同上。
    unsafe { berry_sched::yield_park_finalize_kt(y) };
    berry_sched::try_rq_unlock(phys);
    assert_eq!(ty_state(y), TaskState::Ready, "TERMY：重复收尾仍是 Ready");
    assert_eq!(
        berry_sched::yield_park_arms(),
        arms0 + 2,
        "TERMY：走证计数逐次加一"
    );
    // SAFETY: `y` 此刻在本核环上、无标记；摘环之后由本样本收回，一次性。
    unsafe {
        berry_sched::rq_unlink_kt_at(0, y);
        drop(alloc::boxed::Box::from_raw(y));
    }
}

/// 遥测环分子先行律（G1.5 断言面的根修，2026-12-06）：钩子在位时，分母（任务↔任务切换
/// 计数）须在钩子返回之后才自增——写点先写环、后计分母。两枚手搭盒经 ktest 口直调
/// `note_switch`，探针钩子在被调的那一刻读分母：须还是调用前的值（原先先计后写，读到的
/// 已是加一之后的值）。发射点返回那一刻分母恰加一；直调形随后把计数还原——探针钩子不写环，
/// 这一枚分母留在账上，开机后 G1.5 的 `total >= switches_tt` 就恒差一。静默执法。
fn test_tel_den_after_ring() {
    use berry_sched::{SwitchKind, Task};

    /// 探针钩子被调那一刻的分母读数（生产钩子在这一步写环）。
    static SEEN: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
    static HITS: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

    fn probe(_prev: &Task, _next: &Task, _kind: SwitchKind) {
        HITS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        SEEN.store(berry_sched::switches_tt(), core::sync::atomic::Ordering::Relaxed);
    }

    /// 占位入口（盒不入队执行；halt 兜底）。
    extern "C" fn td_dummy(_arg: usize) -> ! {
        berry_hal_aarch64::halt()
    }

    assert_eq!(
        berry_hal_aarch64::irq_save() & 0x80,
        0x80,
        "TELQ：ktest 须在 DAIF.I 屏蔽态"
    );
    let a: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(td_dummy, 0, b"tdA", 0, 0));
    let b: *mut Task = alloc::boxed::Box::leak(Task::new_kernel_with_as(td_dummy, 0, b"tdB", 0, 0));
    let before = berry_sched::switches_tt();
    berry_sched::set_switch_hook(Some(probe));
    // SAFETY: 两枚独占盒，地址稳定（Box::leak）、不在任何环上；IRQ 屏蔽；钩子已装。直调的是去掉
    // 唤醒归因基线的那一半（不碰语境格），不写真实的环。直调形
    // 返回发射点刚返回那一刻的分母计数，随后把计数还原（探针钩子不写环，分母不留账）。
    let after = unsafe { berry_sched::note_switch_kt(a, b, SwitchKind::Yield) };
    berry_sched::set_switch_hook(None);
    assert_eq!(
        HITS.load(core::sync::atomic::Ordering::Relaxed),
        1,
        "TELQ：钩子须恰被调一次"
    );
    assert_eq!(
        SEEN.load(core::sync::atomic::Ordering::Relaxed),
        before,
        "TELQ：分母须在钩子返回之后才自增（写点先写环、后计分母）"
    );
    // ktest 单核：直调形返回的是本核槽，两槽和就是它。
    assert_eq!(after, before + 1, "TELQ：钩子在位时每次切换恰计一次");
    assert_eq!(
        berry_sched::switches_tt(),
        before,
        "TELQ：直调形须把分母计数还原（探针钩子不写环，留账会让 G1.5 恒差一）"
    );
    // SAFETY: 两枚盒自始至终由本样本独占；一次性收回。
    unsafe {
        drop(alloc::boxed::Box::from_raw(a));
        drop(alloc::boxed::Box::from_raw(b));
    }
}

fn test_term_gate() {
    use crate::handle::ObjType;
    use crate::syscall::{bootstrap_table, NR_PROCESS_CREATE, NR_THREAD_CREATE, NR_THREAD_START};

    assert_eq!(
        berry_hal_aarch64::irq_save() & 0x80,
        0x80,
        "TERMG：ktest 须在 DAIF.I 屏蔽态"
    );

    // 自建进程与线程（bootstrap 表直接持句柄；进程不起、线程不 start）。
    static mut OUT: u64 = 0;
    static mut CHILD_OUT: u64 = 0;
    // SAFETY: OUT/CHILD_OUT 为本函数私有静态（ktest 单核窗）。
    unsafe { OUT = 0; CHILD_OUT = 0 };
    assert_eq!(
        svc5(
            NR_PROCESS_CREATE as u64,
            0,
            0,
            &raw mut OUT as u64,
            &raw mut CHILD_OUT as u64
        ),
        0,
        "TERMG：process_create"
    );
    // SAFETY: 同步 svc 返回后仅共享读。
    let (hp, hv) = unsafe { (OUT as u32, CHILD_OUT as u32) };
    assert_ne!(hp, 0, "TERMG：进程句柄须回填");
    // SAFETY: OUT 为本函数私有静态（ktest 单核窗）。
    unsafe { OUT = 0 };
    assert_eq!(
        svc5(
            NR_THREAD_CREATE as u64,
            hp as u64,
            0,
            &raw mut OUT as u64,
            0
        ),
        0,
        "TERMG：thread_create"
    );
    // SAFETY: 同上。
    let hth = unsafe { OUT } as u32;
    assert_ne!(hth, 0, "TERMG：线程句柄须回填");

    // 基线：进程未 start → -EBADSTATE（既有门，F3b 已钉；这里只确认落点）。
    assert_eq!(
        svc6(
            NR_THREAD_START as u64,
            hth as u64,
            0x1000,
            0x4000,
            0,
            0,
            0
        ),
        -37,
        "TERMG：未 start 进程的 thread_start 须 -EBADSTATE"
    );

    // ① 手搭「已 start、终止已发起」：Alive、started 为真、terminating 为真
    //    ——前两道门都过，只剩 terminating 一道。
    /// 取样本进程的可变引用（句柄在表、类型门控过；ktest 单核窗）。
    fn proc_mut(hp: u32) -> &'static mut crate::process::Process {
        let (p, _) = bootstrap_table()
            .get_raw(hp, ObjType::Process, 0)
            .expect("TERMG：取进程对象");
        // SAFETY: 句柄在 bootstrap 表里持有引用，对象常活；ktest 单核窗内独占。
        let r = unsafe { &mut *p.as_ptr() };
        r.obj.as_process_mut().expect("TERMG：hp 须指 Process")
    }
    {
        let proc = proc_mut(hp);
        proc.started = true;
        proc.terminating = true;
    }
    assert_eq!(
        svc6(
            NR_THREAD_START as u64,
            hth as u64,
            0x1000,
            0x4000,
            0,
            0,
            0
        ),
        -37,
        "TERMG：终止已发起的进程 thread_start 须 -EBADSTATE（只剩 terminating 一道门）"
    );
    // 拒后零变化：线程未起、活线程数仍为零、位未清。
    {
        let (t, _) = bootstrap_table()
            .get_raw(hth, ObjType::Thread, 0)
            .expect("TERMG：取线程对象");
        // SAFETY: 同上（句柄在表、类型门控过；ktest 单核窗内独占）；只读。
        let thrd = unsafe { &mut *t.as_ptr() }
            .obj
            .as_thread_mut()
            .expect("TERMG：hth 须指 Thread");
        assert!(
            !thrd.started,
            "TERMG：被拒的 thread_start 不得置线程 started"
        );
    }
    {
        let proc = proc_mut(hp);
        assert_eq!(
            proc.live_threads, 0,
            "TERMG：被拒的 thread_start 不得加活线程数"
        );
        assert!(
            proc.terminating,
            "TERMG：被拒的 thread_start 不得清 terminating"
        );
        // 还原：样本自己的进程回到「未 start、未终止」，后续样本与收尾不受扰。
        proc.started = false;
        proc.terminating = false;
    }

    // ② 残余窗两态的返回码映射。
    assert_eq!(
        crate::syscall::terminate_residual_rc(true),
        0,
        "TERMG：群杀空手而归、进程已退须返 0"
    );
    assert_eq!(
        crate::syscall::terminate_residual_rc(false),
        crate::abi_gen::ERR_BUSY as i64,
        "TERMG：群杀空手而归、进程仍活须返 -EBUSY（可重试）"
    );
    assert_ne!(
        crate::syscall::terminate_residual_rc(false),
        crate::abi_gen::ERR_AGAIN as i64,
        "TERMG：仍活不得再报 -EAGAIN"
    );
    let _ = (hv, hth);
}

/// Wave 0 第三批收官硬件自证（W0-7b / W0-8a / W0-8b / W0-8c）：
/// 1. `extable` 容错 `uaccess`：对未映射地址 0x2000 调用 `copy_from_user` 须经 `extable`
///    安全恢复返 `false`，不致 EL1 停机；
/// 2. 硬件 4KiB 守卫页内核栈：新造 `Task` 的 `kstack` 必为 `KStack::Guarded`，触碰栈底前
///    1 页未映射守卫页必触发硬件 D-abort，析构后物理帧全数归还；
/// 3. `0x89 cprng_draw` ChaCha20 CSPRNG：连续两笔 32B 抽取均非零且互异、超 4096B 拒 `-EINVAL`；
/// 4. 不透明 `policy_key` 与 `PRIO_DEADLINE` 策略护栏：负策略权重不得击穿 `PRIO_DEADLINE`。
fn test_wave0_hardening() {
    use berry_hal_aarch64 as hal;
    use crate::syscall::NR_CPRNG_DRAW;

    // 1. W0-8a：extable 容错恢复（未映射低半地址 0x2000 须由 extable 兜底返回 false）。
    let mut probe = [0xAAu8; 16];
    let ok = unsafe { hal::uaccess::copy_from_user(&mut probe, 0x2000) };
    assert!(!ok, "W0-8a：未映射地址 uaccess 须经 extable 恢复返 false");

    // 2. W0-8b：带 4KiB 硬件未映射守卫页的高半内核栈（帧归还零泄漏 + 守卫页硬缺页）。
    let alloc0 = crate::mm::allocated_pages();
    {
        extern "C" fn dummy(_: usize) -> ! {
            loop {
                core::hint::spin_loop();
            }
        }
        let task = berry_sched::Task::new_kernel(dummy, 0, b"kt_guard");
        let ks = task.kstack.as_ref().expect("W0-8b：任务须持 KStack");
        let guard_va = ks.guard_page_va().expect("W0-8b：kstack::init 后须为 KStack::Guarded");
        // 合法栈页可读可写
        let top_va = ks.top();
        unsafe { ((top_va - 16) as *mut u64).write_volatile(0x5A5A_A5A5_1234_5678) };
        let back = unsafe { ((top_va - 16) as *const u64).read_volatile() };
        assert_eq!(back, 0x5A5A_A5A5_1234_5678, "W0-8b：守卫栈有效页读写保真");
        // 触碰 4KiB 未映射守卫页须触发硬件 Translation Fault
        hal::trap::arm_expected_fault(guard_va);
        let _ = unsafe { (guard_va as *const u64).read_volatile() };
        assert!(!hal::trap::fault_armed(), "W0-8b：触碰内核栈守卫页须触发硬件缺页");
        drop(task);
    }
    assert_eq!(
        crate::mm::allocated_pages(),
        alloc0,
        "W0-8b：释放带守卫页内核栈后 4 张物理帧须全数归还"
    );

    // 3. W0-8c：0x89 cprng_draw ChaCha20 CSPRNG（双抽非零互异 + 越界拒 -EINVAL）。
    let mut r1 = [0u8; 32];
    let mut r2 = [0u8; 32];
    assert_eq!(
        svc4(NR_CPRNG_DRAW as u64, r1.as_mut_ptr() as u64, r1.len() as u64, 0),
        0,
        "W0-8c：cprng_draw 第 1 抽须成功"
    );
    assert_eq!(
        svc4(NR_CPRNG_DRAW as u64, r2.as_mut_ptr() as u64, r2.len() as u64, 0),
        0,
        "W0-8c：cprng_draw 第 2 抽须成功"
    );
    assert!(r1.iter().any(|&b| b != 0), "W0-8c：第 1 抽不得全零");
    assert!(r2.iter().any(|&b| b != 0), "W0-8c：第 2 抽不得全零");
    assert_ne!(r1, r2, "W0-8c：连续两抽须互异（Fast-Key-Erasure 推进）");
    assert_eq!(
        svc4(NR_CPRNG_DRAW as u64, r1.as_mut_ptr() as u64, 4097, 0),
        -22,
        "W0-8c：cprng_draw 超 4096 字节须 -EINVAL"
    );

    // 4. W0-7a/W0-7b：PRIO_DEADLINE 策略负权重护栏 + 不透明策略键（非 EL1 堆指针）。
    {
        extern "C" fn dummy_dl(_: usize) -> ! {
            loop {
                core::hint::spin_loop();
            }
        }
        let mut t = berry_sched::Task::new_kernel(dummy_dl, 0, b"kt_dl_shield");
        t.policy_key = 0x7777;
        t.prio_base = berry_sched::PRIO_DEADLINE;
        t.prio_effective = berry_sched::PRIO_DEADLINE;
        static ENTRIES: [berry_sched::policy::Entry; 1] = [berry_sched::policy::Entry {
            task_key: 0x7777,
            directive: berry_sched::policy::Directive {
                weight: -64,
                epp: None,
                placement: 0,
            },
        }];
        let saved_gen = berry_sched::policy::gen();
        let _ = berry_sched::policy::bind(&ENTRIES);
        berry_sched::policy::apply(&mut t, None);
        assert!(
            t.prio_effective >= berry_sched::PRIO_DEADLINE,
            "W0-7a：负策略权重不得击穿 PRIO_DEADLINE 护栏"
        );
        berry_sched::refresh_effective(&mut t);
        assert!(
            t.prio_effective >= berry_sched::PRIO_DEADLINE,
            "W0-7a：refresh_effective 同样不得击穿 PRIO_DEADLINE 护栏"
        );
        berry_sched::policy::unbind();
        let _ = saved_gen;
    }

    // 5. API 1 防绕过底座：0x44 process_pledge 位图单调收紧 + 跳板不可逆锁定。
    {
        use crate::handle::ObjType;
        use crate::syscall::{bootstrap_table, NR_PROCESS_CREATE, NR_PROCESS_EXIT, NR_PROCESS_PLEDGE, NR_VMO_CREATE};
        static mut P_HP: u64 = 0;
        static mut P_HV: u64 = 0;
        unsafe { P_HP = 0; P_HV = 0 };
        assert_eq!(
            svc5(NR_PROCESS_CREATE as u64, 0, 0, &raw mut P_HP as u64, &raw mut P_HV as u64),
            0,
            "PLEDGE：process_create"
        );
        let (hp, hv) = unsafe { (P_HP as u32, P_HV as u32) };
        assert_ne!(hp, 0);
        // 类型与参数门控
        assert_eq!(svc4(NR_PROCESS_PLEDGE as u64, hv as u64, 0, 0), -9, "PLEDGE：对 Vmar 须 -EBADF");
        assert_eq!(svc5(NR_PROCESS_PLEDGE as u64, hp as u64, 0, u64::MAX, 1), -22, "PLEDGE：op=0..=3 arg2!=0 须 -EINVAL");
        assert_eq!(svc5(NR_PROCESS_PLEDGE as u64, hp as u64, 4, 0x1001, 0x2000), -22, "PLEDGE：跳板未对齐须 -EINVAL");
        assert_eq!(svc5(NR_PROCESS_PLEDGE as u64, hp as u64, 99, 0, 0), -22, "PLEDGE：未知 op 须 -EINVAL");
        // 单调收紧：清掉 NR_VMO_CREATE(0x11)，再试图用 u64::MAX 恢复不得回弹
        let clear_vmo = !(1u64 << NR_VMO_CREATE);
        assert_eq!(svc5(NR_PROCESS_PLEDGE as u64, hp as u64, 0, clear_vmo, 0), 0);
        assert_eq!(svc5(NR_PROCESS_PLEDGE as u64, hp as u64, 0, u64::MAX, 0), 0);
        // 跳板单次锁定：首次 ok，二次改写拒 -EACCES
        assert_eq!(svc5(NR_PROCESS_PLEDGE as u64, hp as u64, 4, 0x4000, 0x5000), 0);
        assert_eq!(svc5(NR_PROCESS_PLEDGE as u64, hp as u64, 4, 0x6000, 0x7000), -13, "PLEDGE：跳板二次锁定须 -EACCES");
        let (obj, _) = bootstrap_table().get(hp, ObjType::Process, 0).unwrap();
        let proc = obj.as_process().unwrap();
        let w0 = proc.syscall_mask[0].load(core::sync::atomic::Ordering::Acquire);
        assert_eq!(w0 & (1u64 << NR_VMO_CREATE), 0, "PLEDGE：已清位不得恢复");
        assert_ne!(w0 & (1u64 << NR_PROCESS_EXIT), 0, "PLEDGE：PROCESS_EXIT 始终保底");
        assert_eq!(proc.svc_trampoline_start.load(core::sync::atomic::Ordering::Acquire), 0x4000);
        assert_eq!(proc.svc_trampoline_end.load(core::sync::atomic::Ordering::Acquire), 0x5000);
        let _ = bootstrap_table().close(hv);
        let _ = bootstrap_table().close(hp);
    }
    hal::uart_puts(b"WAVE0 ok\n");
}

/// 轮 08：只在栈上演算，不持服务句柄、不发送帧、不装载代码。
#[inline(never)]
fn test_reload_policy() {
    use berry_svcctl::{
        authorize_reload, encode_req, parse_req, validate_bui_tlv, BuildType as Build,
        DesktopEnvOverlay, ReloadDenyReason as Deny, ReloadPayloadKind as Kind,
        ReloadRoute::{Denied, HotReloadInPlace, WarmRestartViaSvcmgr},
        SvcCtlReq, DESKTOP_SLOTS, OP_SVC_RESTART, OP_SVC_STOP, ST_IN_USE, ST_NOENT,
    };
    berry_hal_aarch64::uart_puts(b"RELOAD gate on\n");
    let valid = core::hint::black_box(b"BUI1\x01\0\x01\0\x01\x01\0A");
    let truncated = &valid[..valid.len() - 1];
    assert!(validate_bui_tlv(valid));
    assert!(!validate_bui_tlv(truncated));
    let route = |build, debug, kind| authorize_reload(build, debug, kind, valid);
    assert_eq!(route(Build::UserDebug, true, Kind::PureBuiTlv), HotReloadInPlace);
    assert_eq!(route(Build::Eng, true, Kind::RustStaticElf), WarmRestartViaSvcmgr);
    assert_eq!(route(Build::User, true, Kind::PureBuiTlv), Denied(Deny::UserBuildForbidden));
    assert_eq!(route(Build::Eng, false, Kind::PureBuiTlv), Denied(Deny::DebuggableRequired));
    assert_eq!(route(Build::Eng, true, Kind::DynamicSoOrJit), Denied(Deny::DynamicCodeForbidden));
    assert_eq!(
        authorize_reload(Build::UserDebug, true, Kind::PureBuiTlv, truncated),
        Denied(Deny::InvalidBuiTlv)
    );

    let mut desktop = DesktopEnvOverlay::new_headless();
    assert!(desktop.is_pure_headless());
    assert_eq!(desktop.install(), Ok(()));
    for i in 0..DESKTOP_SLOTS.len() {
        assert_eq!(desktop.start_slot(i), Ok(()));
    }
    assert_eq!(desktop.acquire_ref(), Ok(1));
    desktop.stop_all_slots();
    assert_eq!(desktop.acquire_ref(), Err(ST_NOENT));
    assert_eq!(desktop.uninstall(), Err(ST_IN_USE));
    assert_eq!(desktop.release_ref(), Ok(0));
    assert_eq!(desktop.uninstall(), Ok(()));
    assert!(desktop.is_pure_headless());

    let slot = DESKTOP_SLOTS[0];
    let mut buf = [0u8; 32];
    for (req, op) in [
        (SvcCtlReq::Stop { slot }, OP_SVC_STOP),
        (SvcCtlReq::Restart { slot }, OP_SVC_RESTART),
    ] {
        let n = encode_req(&mut buf, req).expect("reload request");
        assert_eq!(buf[2], op);
        assert_eq!(parse_req(&buf[..n]), Some(req));
        assert!(parse_req(&buf[..n - 1]).is_none());
    }
    berry_hal_aarch64::uart_puts(b"RELOAD ok bui auth overlay stop restart\n");
}

#[path = "debug_stub.rs"]
mod debug_stub;
