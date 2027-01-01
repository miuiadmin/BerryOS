//! 同一份启动快照决定时钟分级、PSCI/GIC、物理同胞和 EM；不持有 DTB 指针。
use berry_dtbface::cpus::{self, idle, opp, CPUS_MAX};
use berry_hal_aarch64::{gic, smp, uart_put_dec as dec, uart_puts as puts};
use berry_sched::{em, sched};

const _: () = {
    assert!(CPUS_MAX == smp::MAX_CPUS_V2);
    assert!(opp::POINTS == em::EM_POINTS_MAX);
    assert!(opp::TABLES == em::EM_DOMAINS_MAX);
};

pub struct Platform {
    nr: usize,
    mpidrs: [u64; CPUS_MAX],
    peers: [u32; CPUS_MAX],
    caps: Option<[u32; CPUS_MAX]>,
    requested_opp: bool,
    model: Option<opp::Model>,
    /// 根子节点 `simple-battery`（`berry_dtbface::simple_battery`）：`Some(mwh)` = 有电池
    /// （`0` = 有电池、容量未知），`None` = 无节点 / DTB 畸形不可判定 / 走 fw_cfg 形态注入。
    battery_mwh: Option<u32>,
    /// 启动核的 `cpu-idle-states`（`berry_dtbface::cpus::idle::parse`，按退出延迟升序）；`None` = 无/坏表。
    idle: Option<idle::IdleStates>,
    /// 每核所属簇的 CPU 掩码（`cpu-map` 簇层成员；无簇层 = 0——簇级 power down 一律不放行）。
    cluster_masks: [u32; CPUS_MAX],
    /// 按簇分组的空闲表（per-cluster；每颗 cpu 按自己的 `cpu-idle-states` 列表入组）；`None` = 无/坏表。
    idle_groups: Option<idle::IdleGroups>,
    /// DT `/psci` 的 method：Some(true) = smc、Some(false) = hvc、None = 无节点——只用来对拍钉死的 HVC conduit。
    psci_method_smc: Option<bool>,
    /// DT `/firmware/scmi`（K4）：None = 无/坏；Some(None) = 有 firmware 无 scmi；Some(Some(info)) = 在。
    pub(crate) scmi: Option<Option<berry_dtbface::scmi::ScmiInfo>>,
    /// K4：shmem 页物理地址与 performance-domain 绑定（`parse` 时从 DT 取好，install 的 glue 不再碰树）。
    pub(crate) scmi_reg: Option<u64>,
    pub(crate) perf_domains: Option<berry_dtbface::scmi::PerfDomains>,
    /// K4：`/chosen/bootargs` 含 `berry,scmi-probe`（真板闸门；QEMU 用 fw_cfg）。
    pub(crate) scmi_gate: bool,
}

impl Platform {
    #[inline(never)]
    pub fn parse(tree: &[u8]) -> Option<Self> {
        let boot: u64;
        // SAFETY: 只读当前核亲和号，不依赖尚未安装的 TPIDR。
        unsafe {
            core::arch::asm!("mrs {}, mpidr_el1", out(reg) boot, options(nostack, nomem, preserves_flags));
        }
        let topo = cpus::parse_cpu_topo(tree, boot)?;
        let nr = topo.nr;
        let requested_opp = topo.opp_table[..nr].iter().any(|&v| v != 0);
        let model = if requested_opp {
            opp::parse(tree, &topo)
        } else {
            None
        };
        let caps = model
            .as_ref()
            .map(|m| m.capacities)
            .or_else(|| topo.capacities(None));
        let peers = core::array::from_fn(|cpu| topo.siblings(cpu));
        // K3 刀 2a：DT 电池描述 → 电源分型输入。DTB 畸形时 cpus 解析已先返 None，这里只会是
        // `Some(Some/None)`；保守再兜一层 `flatten`——不可判定当无电池（形态注入/缺省分型接管）。
        let battery_mwh = berry_dtbface::simple_battery(tree).flatten();
        // K3 刀 2b：`cpu-idle-states`（启动核的列表——同簇同表是绑定前提）。坏表 → None → 缺省 ARM 阶梯。
        let idle = idle::parse(tree, boot);
        let idle_groups = idle::parse_groups(tree, boot);
        let psci_method_smc = berry_dtbface::psci_method_is_smc(tree);
        let scmi = berry_dtbface::scmi::parse_protocols(tree);
        let scmi_reg = berry_dtbface::scmi::scmi_shmem_reg(tree);
        let perf_domains = berry_dtbface::scmi::parse_perf_domains(tree);
        let scmi_gate = berry_dtbface::chosen_bootargs_has(tree, b"berry,scmi-probe");
        let cluster_masks = core::array::from_fn(|cpu| {
            topo.map.cluster_of(cpu).map_or(0, |c| topo.map.cluster_members(c))
        });
        Some(Self {
            nr,
            mpidrs: topo.mpidr,
            peers,
            caps,
            requested_opp,
            model,
            battery_mwh,
            idle,
            cluster_masks,
            idle_groups,
            psci_method_smc,
            scmi,
            scmi_reg,
            perf_domains,
            scmi_gate,
        })
    }

    /// DT `cpu-idle-states`（升序表；`None` = 无/坏表）。
    pub fn idle_states(&self) -> Option<idle::IdleStates> {
        self.idle
    }

    /// 按簇分组的空闲表（`None` = 无/坏表）。
    pub fn idle_groups(&self) -> Option<idle::IdleGroups> {
        self.idle_groups
    }

    /// DT `simple-battery` 的电池能量（mWh；`Some(0)` = 有电池、容量未知；`None` = 无电池节点）。
    pub fn battery_energy_mwh(&self) -> Option<u32> {
        self.battery_mwh
    }

    fn symmetric(&self) -> bool {
        self.caps
            .as_ref()
            .is_none_or(|caps| caps[..self.nr].iter().all(|&c| c == caps[0]))
    }

    pub fn slice_hz(&self) -> u16 {
        let mut caps = berry_sched::HardwareCaps::zeroed();
        caps.nr_cpus = self.nr as u16;
        caps.max_cpu_capacity = 1024;
        caps.is_symmetric_domains = self.symmetric();
        berry_sched::sched_policy_from_caps(&caps).slice_hz
    }
}

/// # Safety
/// 仅在 GIC 初始化与 ktest 结束后、sched::init 与 CPU_ON 之前，单写者关 IRQ 调用。
/// 返回 false 表示硬件路由与描述冲突，留在启动核；不能拿默认编号再试一遍。
#[inline(never)]
pub unsafe fn install(platform: Option<&Platform>) -> bool {
    let Some(p) = platform else {
        unsafe { em::boot_qemu_virt() };
        return true;
    };
    unsafe { em::boot_clear() };
    if !unsafe { gic::install_cpu_targets(&p.mpidrs[..p.nr]) } {
        puts(b"CPU-DT incompatible interrupt routes; boot CPU only\n");
        return false;
    }
    if let Some(caps) = &p.caps {
        for (cpu, &cap) in caps.iter().take(p.nr).enumerate() {
            smp::set_cpu_capacity(cpu as u32, cap);
        }
        // DT 容量在席 = 权威：副核 bring-up 不再用 MIDR 猜值覆盖（DT 合法给 1024 的大核簇
        // 此前被砍成 MIDR 推值——probe-arm-dt 合成表坐实）。
        smp::set_caps_authoritative(true);
    } else {
        // DT 无 `capacity-dmips-mhz`（virt 缺省）：主核回 MIDR 推值（刀 a 补丁——ktest 的显式 1024
        // 前提不得泄进生产 boot；`ktest::run` 出口已还原，这里是消费边界的二道保险）。副核在
        // `secondary_ready` 自设（MIDR 是 per-core 寄存器，只有本核读得到）。
        smp::set_caps_authoritative(false);
        smp::set_cpu_capacity(0, smp::capacity_for_midr(smp::midr()));
    }
    // 刀 3-3 前置⑤·簇 refcount：簇掩码交给 HAL（`cpu-map` 簇层；无簇层 = 0）。
    for (cpu, &mask) in p.cluster_masks.iter().take(p.nr).enumerate() {
        smp::set_cluster_mask(cpu, mask);
    }
    // K3 刀 2b：DT 空闲状态 → C-state 注册表（DT 没说或缺省 ARM 阶梯不动）。
    // per-cluster（刀 2b 后半）：启动核所在组装成全局表（既有路径），其余组按 CPU 掩码注册成簇表；
    // 掩码由组内 MPIDR 亲和域对本 Platform 的核号反查得到。
    if let (Some(idle), Some(groups)) = (p.idle_states(), p.idle_groups()) {
        // SAFETY: 见 fn 头——boot 单写者、IRQ 屏蔽、副核未起。
        let n = unsafe { fill_idle_table(0, idle) };
        let registered = n > 0 && berry_sched::register_cstates(Some(unsafe { idle_table_slice(0, n) }));
        let boot_group = groups.group_of(berry_dtbface::cpus::mpidr_affinity(p.mpidrs[0])).unwrap_or(0);
        let mut clusters = 0usize;
        let mut masks = [0u32; berry_sched::CSTATES_CLUSTERS_MAX];
        for g in 0..groups.count {
            if g == boot_group {
                continue;
            }
            let grp = &groups.groups[g];
            let mut mask = 0u32;
            for cpu in 0..p.nr {
                let aff = berry_dtbface::cpus::mpidr_affinity(p.mpidrs[cpu]);
                if grp.affs[..grp.cpus].contains(&aff) {
                    mask |= 1 << cpu;
                }
            }
            let slot = clusters + 1;
            if mask == 0 || slot >= berry_sched::CSTATES_CLUSTERS_MAX {
                break;
            }
            // SAFETY: 同上；slot < 数组长。
            let m = unsafe { fill_idle_table(slot, grp.states) };
            if m > 0 && berry_sched::register_cstates_for(mask, Some(unsafe { idle_table_slice(slot, m) })) {
                masks[clusters] = mask;
                clusters += 1;
            } else {
                break;
            }
        }
        if registered {
            puts(b"CPU-DT idle_states=");
            dec(n as u64);
            puts(b" groups=");
            dec((clusters + 1) as u64);
            for &m in &masks[..clusters] {
                puts(b" mask=");
                dec(u64::from(m));
            }
            puts(b"\n");
        }
    }
    let smt = unsafe { sched::boot_smt_peers(&p.peers[..p.nr]) };
    let mut installed = 0;
    if let Some(model) = &p.model {
        for (index, d) in model.domains.iter().take(model.count).enumerate() {
            let points = d.points.map(|q| em::EmPoint {
                freq_khz: q.khz,
                power_mw: q.mw,
                capacity: q.capacity,
            });
            if !em::em_register(index, d.mask, &points[..d.count]) {
                // 未来注册条件变化也不把半张表交给 governor。
                unsafe { em::boot_clear() };
                installed = 0;
                break;
            }
            installed += 1;
        }
    } else if !p.requested_opp && p.symmetric() {
        // virt 的原生 DT 无 OPP。非对称、缺失频段或坏表不猜测单域。
        unsafe { em::boot_qemu_virt() };
    }
    // K4：SCMI 在不在、走不走 SMC——一行看出来（执行层接上后此处变成真探针的起点）。
    match p.scmi {
        Some(Some(info)) => {
            let perf = info.has(berry_dtbface::scmi::PROTOCOL_PERF);
            puts(b"SCMI dt protocols=");
            dec(info.count as u64);
            puts(b" perf=");
            dec(u64::from(perf));
            puts(b" smc-id=");
            match info.smc_id {
                Some(id) => berry_hal_aarch64::uart_put_hex64(u64::from(id)),
                None => puts(b"none"),
            }
            puts(b"\n");
        }
        Some(None) => puts(b"SCMI dt none (firmware without scmi)\n"),
        None => puts(b"SCMI dt none\n"),
    }
    // K4：SCMI 真板 glue（fw_cfg 闸门默认关；QEMU 上只打 DT 行、不探）。
    if matches!(p.scmi, Some(Some(_))) {
        crate::scmi_exec::boot_probe(p, &p.mpidrs[..p.nr]);
    }
    // PSCI conduit 对拍（刀 3-4 前置）：DT `/psci` 说 smc 而内核钉 HVC——真机 ATF@EL3 必红，这里先喊出来。
    match p.psci_method_smc {
        Some(true) => puts(b"PSCI dt method=smc WARN conduit=hvc pinned (ATF at EL3 needs SMC)\n"),
        Some(false) => puts(b"PSCI dt method=hvc conduit=hvc\n"),
        None => puts(b"PSCI dt method=none conduit=hvc\n"),
    }
    puts(b"CPU-DT slots=");
    dec(p.nr as u64);
    puts(b" opp_domains=");
    dec(installed);
    puts(b" smt_threads=");
    dec(if smt {
        p.peers.iter().filter(|&&m| m != 0).count() as u64
    } else {
        0
    });
    puts(b"\n");
    true
}

/// 在真正完成 HB2 后审视调度器消费的掩码，不把描述核数当作上线成功数。
pub fn report() {
    let online = berry_sched::schedulable_cpu_mask();
    puts(b"CPU-DT live=");
    dec(u64::from(online));
    puts(b" caps=");
    let mut bits = online;
    while bits != 0 {
        let cpu = bits.trailing_zeros();
        bits &= bits - 1;
        dec(u64::from(smp::cpu_capacity(cpu)));
        if bits != 0 {
            puts(b",");
        }
    }
    puts(b" peers0=");
    dec(u64::from(sched::smt_siblings(0)));
    puts(b" pm=");
    if let Some(sample) = em::pm_sample() {
        for d in sample.domains.iter().filter(|d| d.mask != 0) {
            for v in [d.mask, d.tier, d.capacity, d.min_khz, d.max_khz] {
                dec(u64::from(v));
                puts(b":");
            }
            puts(b";");
        }
    } else {
        puts(b"none");
    }
    puts(b"\n");
}

/// DT 空闲状态表（`install_idle_states` 单写者写入；注册后只读——`register_cstates` 持 `&'static` 切片）。
/// 槽 0 = 全局（启动核簇）表；槽 1.. = 按簇掩码注册的簇表（per-cluster 空闲表）。
static mut IDLE_TABLES: [[berry_sched::CStateDesc; berry_sched::CSTATES_MAX]; berry_sched::CSTATES_CLUSTERS_MAX] =
    [[berry_sched::CStateDesc { exit_lat_ns: 0, min_residency_ns: 0, power_mw: 0, psci_param: 0 }; berry_sched::CSTATES_MAX];
        berry_sched::CSTATES_CLUSTERS_MAX];

/// 槽 `slot` 前 `n + 1` 档的 `&'static` 视图（注册表要 `'static`）。
///
/// # Safety
/// 槽 `slot` 已由 [`fill_idle_table`] 写满 `n + 1` 档且此后只读。
unsafe fn idle_table_slice(slot: usize, n: usize) -> &'static [berry_sched::CStateDesc] {
    // SAFETY: 调用契约——静态存储、下标 < 数组长、长度刚写满。
    unsafe {
        let base = (&raw const IDLE_TABLES).cast::<[berry_sched::CStateDesc; berry_sched::CSTATES_MAX]>();
        core::slice::from_raw_parts(base.add(slot.min(berry_sched::CSTATES_CLUSTERS_MAX - 1)).cast::<berry_sched::CStateDesc>(), n + 1)
    }
}

/// DT 空闲状态 → C-state 注册表（K3 刀 2b）：隐式 WFI（C0：1 µs 退出 / 0 驻留 / 500 mW——与缺省
/// 阶梯同值）打头，DT 状态按退出延迟升序接后。退出延迟 ≤ 1 µs 的 DT 状态与 C0 不严格单调 →
/// 整表不装（缺省表接管）。功耗绑定不给——按深度线性阶梯 200 → 10 mW 占位（TEO 只要单调：
/// 越深越省）。返回装了几档 DT 状态（0 = 没装）。
///
/// # Safety
/// 仅 `install` 调用：boot 单写者、IRQ 屏蔽、副核未起；写完即 `register_cstates` 发布
/// （LEN 先 PTR 后 Release），此后 `IDLE_TABLE` 只读。
unsafe fn fill_idle_table(slot: usize, idle: idle::IdleStates) -> usize {
    let n = idle.count;
    if n == 0 || idle.as_slice().iter().any(|s| s.exit_lat_us <= 1) || slot >= berry_sched::CSTATES_CLUSTERS_MAX {
        return 0;
    }
    // SAFETY: 调用契约——唯一写者；下标 ≤ CSTATES_MAX（IDLE_STATES_MAX + 1）。
    let table = &mut *(&raw mut IDLE_TABLES).cast::<[berry_sched::CStateDesc; berry_sched::CSTATES_MAX]>().add(slot);
    table[0] = berry_sched::CStateDesc { exit_lat_ns: 1_000, min_residency_ns: 0, power_mw: 500, psci_param: 0 };
    for (i, st) in idle.as_slice().iter().enumerate() {
        let depth = i + 1;
        table[depth] = berry_sched::CStateDesc {
            exit_lat_ns: u64::from(st.exit_lat_us) * 1_000,
            min_residency_ns: u64::from(st.min_residency_us) * 1_000,
            power_mw: 200 - (190 * depth as u32) / n as u32,
            // DT 的 arm,psci-suspend-param 原值透传——固件认的是它，不是按深度合成的 level/type。
            psci_param: st.psci_param,
        };
    }
    n
}

/// 拓扑探针（`opt/berry/easdt` 键在席才跑；`tools/probe-arm-dt.py` 消费）：空闲面 `IDLEDT`（注册表
/// 阶梯驱动的选档）+ EAS 异构放置面 `EASDT`。在**真拓扑**
/// （DT 容量 + EM 域已装、副核已上线）上问决策面两次——重活（util 900）须落最高容量域，轻活
/// （util 100，prev 钉在最高容量域的核）须按能量律迁到最低容量域。打一行
/// `EASDT ok big=<cpu>/<cap> little=<cpu>/<cap>`；无 EM（模型被丢弃）打 `EASDT skip`。
/// 只读决策面（`eas_pick_v2_kernel` 零副作用），boot 窗 IRQ 屏蔽态合法。
pub fn eas_dt_probe() {
    // 空闲面先问（坏 OPP 只丢 EM 不丢空闲表——刀 2b）：注册表里的 DT 阶梯须真的驱动选档。
    // 3 ms 定时器：DT 表（WFI / core-sleep 300 µs 驻留 / cluster-sleep 1.5 ms 驻留）选 2；
    // 缺省 ARM 阶梯（C3 驻留 2.5 ms）会选 3——档位差异就是"DT 表在位"的证据。
    let table = berry_sched::active_cstates();
    let depth = berry_sched::TeoIdleGovernor::new().select_cstate(table, 3_000_000, u64::MAX);
    puts(b"IDLEDT ok n=");
    dec(table.len() as u64);
    puts(b" d3ms=");
    dec(depth as u64);
    // 透传证据：深度 1 的 power_state 必须是 DT 的 arm,psci-suspend-param 原值（固件认它）。
    puts(b" ps1=");
    dec(table.get(1).map_or(0, |t| u64::from(t.psci_param)));
    puts(b"\n");
    let online = sched::schedulable_cpu_mask();
    if em::pm_sample().is_none() || online == 0 {
        puts(b"EASDT skip\n");
        return;
    }
    let (mut top_cpu, mut top_cap) = (online.trailing_zeros() as usize, 0u32);
    let mut bits = online;
    while bits != 0 {
        let c = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        let cap = smp::cpu_capacity(c as u32);
        if cap >= top_cap {
            top_cap = cap;
            top_cpu = c;
        }
    }
    // per-cluster 空闲表的消费面证据：顶容量域的核按本核簇取表（合成 DT 里大核只列 cluster-sleep →
    // WFI + 1 态 = n=2，3 ms 选 1），与全局表（n=3 / 选 2）不同——簇外核仍落全局（上面那行）。
    let ctable = berry_sched::active_cstates_for(top_cpu);
    let cdepth = berry_sched::TeoIdleGovernor::new().select_cstate(ctable, 3_000_000, u64::MAX);
    puts(b"IDLEDT cluster cpu=");
    dec(top_cpu as u64);
    puts(b" n=");
    dec(ctable.len() as u64);
    puts(b" d3ms=");
    dec(cdepth as u64);
    puts(b" ps1=");
    dec(ctable.get(1).map_or(0, |t| u64::from(t.psci_param)));
    puts(b"\n");
    // 仅 easdt 探针打印真实采样基线。CPU 被标记为空闲，不代表历史利用率、
    // 热压、频率或测试留下的票据为零，采样异常时必须能区分这些输入。
    puts(b"CPU-DT inputs reserved=");
    dec(u64::from(sched::topo_reserved_mask()));
    puts(b" duty/heat/freq=");
    let mut bits = online;
    while bits != 0 {
        let cpu = bits.trailing_zeros();
        bits &= bits - 1;
        let (_, heat, freq) = smp::cpu_perf_snapshot(cpu);
        dec(u64::from(berry_sched::cpu_util(cpu as usize)));
        puts(b"/");
        dec(u64::from(heat));
        puts(b"/");
        dec(u64::from(freq));
        if bits != 0 { puts(b","); }
    }
    puts(b"\n");
    let pick = |util: u32, prev: usize| {
        berry_sched::eas_pick_v2_kernel(
            util,
            0,
            1024,
            berry_sched::MicroarchClass::Balanced,
            false,
            false,
            prev,
            online,
        )
    };
    let heavy = pick(900, top_cpu);
    let mid = pick(400, top_cpu);
    let light = pick(100, top_cpu);
    // 爆发面：同样的 400，带延迟敏感 + epp_perf（交互/AI 推理的提频意图）→ 顶域，不省。
    let burst = berry_sched::eas_pick_v2_kernel(
        400,
        0,
        1024,
        berry_sched::MicroarchClass::Balanced,
        true,
        true,
        top_cpu,
        online,
    );
    let Some(big) = heavy else {
        puts(b"EASDT skip big\n");
        return;
    };
    let Some(little) = light else {
        puts(b"EASDT skip little\n");
        return;
    };
    let Some(burst) = burst else {
        puts(b"EASDT skip burst\n");
        return;
    };
    puts(b"EASDT ok big=");
    dec(big as u64);
    puts(b"/");
    dec(u64::from(smp::cpu_capacity(big as u32)));
    puts(b" mid=");
    let _ = mid.map(|c| {
        dec(c as u64);
        puts(b"/");
        dec(u64::from(smp::cpu_capacity(c as u32)));
    });
    puts(b" little=");
    dec(little as u64);
    puts(b"/");
    dec(u64::from(smp::cpu_capacity(little as u32)));
    puts(b" burst=");
    dec(burst as u64);
    puts(b"/");
    dec(u64::from(smp::cpu_capacity(burst as u32)));
    puts(b"\n");
}
