//! 内核补全计划小刀的 ktest 样本（第二批起；第一批的样本在 ktest.rs 本体）。
//! 由 ktest::run() 末位调用：ktest done 之前、sched::init 之前，单核、中断全屏蔽。全样本静默
//!（零新输出行；改现场的两枚——取频口样本与 DAIF 哨兵——都在样本内恢复入口值）。
pub fn run_batch2() {
    tcr_as_readback();
    contextidr_roundtrip();
    timer_freq_guard();
    gic_banks();
    heap_alloc_lock();
    vmar_drop_guard();
    commit_global_watermark();
    contiguous_vmo_watermark();
    global_twins_take_alloc_lock();
    syscall_call_sites_take_alloc_lock();
    tlbs_template_pin();
}

/// DAIF 恢复向的哨兵：两枚守卫（`AllocGuard`、`TableIrqSaveGuard`）只动 I 位——入口
/// `disable_irq` 置位、析构按入口快照整字写回。ktest 入口 I 位本已置位，置位是空操作，
/// 守卫不按快照写回就看不出差别（拿 F 位当哨兵同理：守卫不碰 F 位，突变靴在案）。
/// 样本先把 I 位解蔽（`msr daifclr, #2`）：此刻分发器各源禁能、定时器未武装，解蔽不产生
/// 中断；入口 DAIF 变成只差 I 位的值，守卫置位后若不按快照写回（留在屏蔽态，或换成别的
/// 值）即红。返回解蔽之前的入口 DAIF，样本收尾经 [`daif_i_sentinel_off`] 写回。
unsafe fn daif_i_sentinel_on() -> u64 {
    let d0 = berry_hal_aarch64::irq_save();
    // SAFETY: 清 DAIF.I（解蔽 IRQ）——只动 I 位；ktest 的单线程窗内，分发器各源禁能、
    // 定时器未武装。
    core::arch::asm!("msr daifclr, #2", options(nostack, preserves_flags));
    d0
}

/// 撤哨兵：把 DAIF 写回 [`daif_i_sentinel_on`] 返回的入口值。
///
/// # Safety
/// 实参只许是同一窗内 `irq_save` 的快照（`irq_restore` 契约）。
unsafe fn daif_i_sentinel_off(d0: u64) {
    berry_hal_aarch64::irq_restore(d0);
}

// ==== 刀一：TCR_EL1.AS 随 ID_AA64MMFR0_EL1.ASIDBits 置位 ====

/// 启动自检的读回样本（mm 总体设计第二节第 1 项）：`TCR_EL1.AS` 置位当且仅当
/// `asid_bits()` 为 16。TCG 上只有读回断言有牙（其 TLB 不带 ASID 标签，跨 255
/// 边界的行为样本无行为差异）——故只钉读回，不做行为样本。
fn tcr_as_readback() {
    use berry_hal_aarch64::{asid_bits, tcr_as_set, tcr_el1};
    let as_set = tcr_as_set();
    let bits = asid_bits();
    assert!(
        as_set == (bits == 16),
        "ASPACE：TCR_EL1.AS 与 asid_bits 不一致（mm 总体设计第二节第 1 项）：tcr_as={} asid_bits={} tcr_el1={:#x}",
        as_set,
        bits,
        tcr_el1()
    );
}

/// `CONTEXTIDR_EL1` 软件镜像的环回样本：七个号（含 2048 的崖两侧——旧 `<< 13` 编码下
/// 号不小于 2048 即被 ARMv8.0 的 `PROCID` 位宽截断）写入后经 `current_asid` 读回须相等，
/// 样本之后读回的仍是入口值。QEMU TCG 忠实保留 32 位，新旧编码都过——行为面只有
/// ARMv8.0 真机才有牙；编码律的牙在 berry-asidface 的宿主机钉板。样本静默。
fn contextidr_roundtrip() {
    use berry_hal_aarch64::{contextidr_roundtrip, current_asid};
    let entry = current_asid();
    for asid in [0x0000u16, 0x0001, 0x00FF, 0x07FF, 0x0800, 0x0801, 0xF321, 0xFFFF] {
        assert_eq!(
            contextidr_roundtrip(asid),
            asid,
            "ASPACE：CONTEXTIDR 软件镜像环回须等于写入的 ASID（PROCID 的 24 位容得下 16 位号）：asid={asid:#06x}"
        );
    }
    assert_eq!(current_asid(), entry, "ASPACE：环回样本须复原入口的 CONTEXTIDR");
}

// ==== 刀二：CNTFRQ 零值守卫 ====

/// 取频判定律三路在目标上重跑 + DTB `/timer` 补值读的合成夹具盖正反面；并断言
/// 样本没有偷调 `timer::init`（片长此刻仍为零）与寄存器读数非零（换算非零）。
fn timer_freq_guard() {
    use alloc::vec::Vec;
    use berry_hal_aarch64::timer::{
        cntfrq, freq_resolve, slice_cycles, ticks_to_ns, FreqOrigin,
    };
    use crate::dtb::root_child_prop;

    // 三路（hal 总体设计频率契约）。
    assert_eq!(
        freq_resolve(62_500_000, None),
        Some((62_500_000, FreqOrigin::Register)),
        "TIMER：寄存器非零取寄存器"
    );
    assert_eq!(
        freq_resolve(62_500_000, Some(24_000_000)),
        Some((62_500_000, FreqOrigin::Register)),
        "TIMER：寄存器非零时 DTB 值不覆盖"
    );
    assert_eq!(
        freq_resolve(0, Some(24_000_000)),
        Some((24_000_000, FreqOrigin::Dtb)),
        "TIMER：寄存器为零而 DTB 值非零取 DTB"
    );
    assert_eq!(freq_resolve(0, None), None, "TIMER：零频且无补值须判致命");
    assert_eq!(freq_resolve(0, Some(0)), None, "TIMER：零值属性不算补值");

    // 合成 DTB 夹具（ktest.rs `test_dtb` 的 fixture 同形，节点名与属性名参数化）。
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
    /// root → 可选深层包一层（"foo"，深度 3 不应命中）→ `node`（带 `prop` =
    /// `val`，`cells` = 4 或 8）。字符串块只收 `prop` 一个名字。
    fn fixture(node: &str, prop: &str, val: u64, cells: usize, deep: bool) -> Vec<u8> {
        const MAGIC: u32 = 0xD00D_FEED;
        const END_NODE: u32 = 2;
        const PROP: u32 = 3;
        const FDT_END: u32 = 9;
        const HDR: usize = 40;
        let mut st: Vec<u8> = Vec::new();
        let mut strings: Vec<u8> = Vec::new();
        push_node(&mut st, "");
        if deep {
            push_node(&mut st, "foo");
        }
        push_node(&mut st, node);
        push_u32(&mut st, PROP);
        push_u32(&mut st, cells as u32);
        push_u32(&mut st, 0); // prop 名在字符串块首位
        strings.extend_from_slice(prop.as_bytes());
        strings.push(0);
        if cells == 4 {
            st.extend_from_slice(&(val as u32).to_be_bytes());
        } else {
            st.extend_from_slice(&val.to_be_bytes());
        }
        push_u32(&mut st, END_NODE); // node
        if deep {
            push_u32(&mut st, END_NODE); // foo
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
    assert_eq!(
        root_child_prop(&fixture("timer", "clock-frequency", 24_000_000, 4, false), b"timer", b"clock-frequency"),
        Some(24_000_000),
        "TIMER：/timer 四字节 clock-frequency 取数"
    );
    assert_eq!(
        root_child_prop(&fixture("timer", "clock-frequency", 62_500_000, 8, false), b"timer", b"clock-frequency"),
        Some(62_500_000),
        "TIMER：/timer 八字节 clock-frequency 取数"
    );
    assert_eq!(
        root_child_prop(&fixture("chosen", "clock-frequency", 24_000_000, 4, false), b"timer", b"clock-frequency"),
        None,
        "TIMER：/timer 节点缺席须得 None"
    );
    assert_eq!(
        root_child_prop(&fixture("timer", "clock-frequency", 24_000_000, 4, true), b"timer", b"clock-frequency"),
        None,
        "TIMER：同名节点挂在更深一层须得 None"
    );
    assert_eq!(
        root_child_prop(&fixture("timer", "clock-frequency", 24_000_000, 3, false), b"timer", b"clock-frequency"),
        None,
        "TIMER：属性值长不是 4 或 8 字节须得 None"
    );

    // 外部样件（dtc 产出，头字段序以规范为准）：夹具与走查器同源手搓时字段序同错则
    // 上面几条照绿、真设备树读不出——目标上也以样件为锚。
    assert_eq!(
        root_child_prop(berry_dtbface::DTC_SAMPLE_DTB, b"timer", b"clock-frequency"),
        Some(berry_dtbface::DTC_SAMPLE_TIMER_HZ),
        "TIMER：dtc 样件的 /timer clock-frequency 须读出（走查器头字段序与规范相抵即红）"
    );

    // 样本自证：没有偷调 timer::init（片长此刻须为零）；解析值非零时换算非零。
    assert_eq!(slice_cycles(), 0, "TIMER：样本不得偷调 timer::init（片长此刻须为零）");
    assert!(
        ticks_to_ns(0x12345) != 0,
        "TIMER：解析值非零时 tick→ns 换算须非零（cntfrq={}）",
        cntfrq()
    );

    // 取频口单源（hal 频率契约）：全系统只经 `timer::cntfrq` 取频，补值靴上它回设备树
    // 补值——时间类换算才成立。样本置注入位（模拟寄存器读零）并带一个测试补值解析，
    // 此后 `cntfrq()` 须回测试补值、tick→ns 按它换算；收尾恢复本靴的解析值（注入位
    // 是否在席也恢复——补值靴本身就是带着注入位或真零寄存器跑的）。
    {
        use berry_hal_aarch64::timer::{
            clear_zero_freq, dtb_freq, inject_zero_freq, resolve_freq, zero_freq_injected,
        };
        const TEST_HZ: u64 = 24_000_000;
        let boot_hz = cntfrq();
        let was_injected = zero_freq_injected();
        // SAFETY: ktest 在 timer::init 之前的 boot 单线程 DAIF 屏蔽窗（三个函数的共同契约）；
        // 测试补值在合理域内，resolve_freq 的致命臂到不了。
        unsafe {
            inject_zero_freq();
            let (f, origin) = resolve_freq(Some(TEST_HZ));
            assert_eq!((f, origin), (TEST_HZ, FreqOrigin::Dtb), "TIMER：寄存器读零而补值在席须取补值");
        }
        assert_eq!(cntfrq(), TEST_HZ, "TIMER：解析之后取频口须回补值（退回直读寄存器即红）：cntfrq={}", cntfrq());
        assert_eq!(ticks_to_ns(TEST_HZ), 1_000_000_000, "TIMER：补值靴上 tick→ns 须按补值换算");
        // SAFETY: 同上窗。
        unsafe {
            clear_zero_freq();
            if was_injected {
                inject_zero_freq();
            }
            resolve_freq(dtb_freq());
        }
        assert_eq!(cntfrq(), boot_hz, "TIMER：样本须恢复本靴的解析值：boot={boot_hz} now={}", cntfrq());
    }
    // vDSO 频率快照取自取频口，成像晚于解析——补值靴上两者相等，快照先于解析即不等。
    assert_eq!(
        crate::vdso::freq_snapshot(),
        cntfrq(),
        "TIMER：vDSO 频率快照须等于取频口（快照成像须晚于取频解析）"
    );
}

// ==== 刀三：GIC 按 bank 初始化与优先级位宽探测 ====

/// 「初始化前注入、初始化后读回为零」样本（hal 总体设计验收第 6 条的 GICv2 半边）：
/// 向最高一组末位 SPI 置使能/挂起/活跃三位 → 前置自检注入落地 → 重跑 `gic::init`
/// → 三位读回为零 → IRQ27 配置读回照过 → 位宽与掩码读口自洽。重跑安全的前提：
/// 此刻中断全屏蔽、副核未拉起、尚无 SPI 被使能，且第一次 `gic::init` 之后到 ktest
/// 结束之间没有别的 GIC 配置步骤——重跑把样本注入的三位清掉，其余配置原样重建。
fn gic_banks() {
    use berry_hal_aarch64::gic::{
        self, banks_of, prio_bits_of, prio_mask_of, top_intid_of, TOP_INTID_CAP,
    };

    // 纯数学在目标上的几枚钉板（host 全表在 berry-wakeface）。
    assert_eq!(banks_of(5), 6, "GIC：组数 = ITLinesNumber 加一");
    assert_eq!(top_intid_of(6), 191, "GIC：六组的末位 INTID 须为 191");
    assert_eq!(prio_bits_of(0xF8), 5, "GIC：读回 0xF8 的前导 1 须为 5 位");
    assert_eq!(prio_mask_of(5), 0xF8, "GIC：五位实现的掩码须为 0xF8");

    let banks = gic::banks();
    assert!(banks >= 2, "GIC：分发器组数须不少于 2（virt 至少一组 SPI），实得 {banks}");
    let top = top_intid_of(banks);
    assert_eq!(
        top,
        core::cmp::min(32 * banks - 1, TOP_INTID_CAP),
        "GIC：末位 INTID 须是最高一组的最高位，32 组时夹到保留号之前（banks={banks}）"
    );

    // SAFETY: ktest 于 DAIF 屏蔽窗内对未使用的 SPI 调用（ktest_inject 契约）。
    unsafe { gic::ktest_inject(top) };
    // 前置自检：注入没落地就停——否则下面的「读回为零」是空过。
    let injected = gic::ktest_state(top);
    assert_eq!(
        injected,
        0b111,
        "GIC：注入未落地（使能/挂起/活跃三位须全 1），实得 {:03b}（banks={banks} top={top}）",
        injected
    );

    // SAFETY: 副核拉起前的屏蔽窗内重跑（gic::init 文档注的例外——此刻无 SPI
    // 被使能、无他核在跑）。
    unsafe { gic::init() };
    let after = gic::ktest_state(top);
    // SAFETY: 同 ktest_inject（复原目标字节）。
    unsafe { gic::ktest_uninject(top) };
    assert_eq!(
        after,
        0,
        "GIC：重跑初始化后末位 SPI 的使能/挂起/活跃三位须全零，实得 {:03b}（banks={banks} top={top}）",
        after
    );
    assert!(gic::verify(), "GIC：重跑初始化后 IRQ27 配置读回不符");
    assert_eq!(gic::banks(), banks, "GIC：重跑初始化后组数须不变（{banks}）");

    // 位宽探测读口自洽：位宽 = 对读回值重算；掩码 = 位宽的最高位全 1；PMR = 掩码。
    let readback = gic::prio_readback();
    assert_ne!(
        readback,
        0,
        "GIC：优先级字节写全 1 读回全零（位宽探测病态——按八位兜底，须人工核机型）"
    );
    let bits = gic::prio_bits();
    assert_eq!(bits, prio_bits_of(readback), "GIC：prio_bits 须等于对读回值重算（readback={readback:#04x}）");
    assert_eq!(gic::prio_mask().count_ones(), bits, "GIC：掩码的置位数须等于位宽（bits={bits}）");
    assert_eq!(gic::prio_mask(), prio_mask_of(bits), "GIC：掩码须是位宽的最高位全 1（bits={bits}）");
    assert_eq!(gic::pmr(), gic::prio_mask() as u32, "GIC：GICC_PMR 读回须等于探测掩码");
}

// ==== 堆与回收：SlabHeap 的 alloc 与 dealloc 入 ALLOC_LOCK ====

/// 堆入锁样本（补全计划「恢复 ALLOC_LOCK 取侧」在默认面的牙）。三条契约：
/// ① 锁往返不留残——slab 路径（小对象）与整页路径（大对象）各自分配前、分配后、
/// 释放后 `ALLOC_LOCK` 都不在手；② 证取过——三次小对象加一次大对象的分配与释放
/// 共八次取锁，取锁计数须至少推进八（堆没入锁即计数不前进）；③ DAIF 恢复向——一次
/// 分配加释放前后 `irq_save` 读数相等，以 I 位当哨兵（见 [`daif_i_sentinel_on`]：入口
/// 解蔽、守卫置位之后须写回解蔽态）。外加零争用基线：ktest 窗单核，外层 CAS
/// 失败计数须恒零。
fn heap_alloc_lock() {
    use berry_hal_aarch64::irq_save;
    use crate::heap::try_box;
    use crate::mm::{alloc_acquires, alloc_contended, alloc_lock_held};

    assert!(!alloc_lock_held(), "HEAP：样本入口 ALLOC_LOCK 不得在身（更早路径漏放）");
    let daif0 = irq_save();
    let n0 = alloc_acquires();

    // ① 加 ②：三次小对象，走 slab 路径。
    for _ in 0..3 {
        assert!(!alloc_lock_held(), "HEAP：slab 路径分配前 ALLOC_LOCK 须不在手");
        let b = try_box(0u64).expect("HEAP：try_box 小对象");
        assert!(!alloc_lock_held(), "HEAP：slab 路径 alloc 返回后 ALLOC_LOCK 须已放");
        drop(b);
        assert!(!alloc_lock_held(), "HEAP：slab 路径 dealloc 返回后 ALLOC_LOCK 须已放");
    }
    // ① 加 ②：一次大对象，走整页路径（4KiB 超过 slab 最大 size-class 2048）。
    assert!(!alloc_lock_held(), "HEAP：整页路径分配前 ALLOC_LOCK 须不在手");
    let big = try_box([0u8; 4096]).expect("HEAP：try_box 整页对象");
    assert!(!alloc_lock_held(), "HEAP：整页路径 alloc 返回后 ALLOC_LOCK 须已放");
    drop(big);
    assert!(!alloc_lock_held(), "HEAP：整页路径 dealloc 返回后 ALLOC_LOCK 须已放");

    let n1 = alloc_acquires();
    assert!(
        n1 >= n0 + 8,
        "HEAP：三次小对象加一次大对象的分配与释放须至少取 ALLOC_LOCK 八次（堆入锁的牙——不入锁则计数不前进）：n0={n0} n1={n1}"
    );
    assert_eq!(
        alloc_contended(),
        0,
        "HEAP：ktest 窗单核，ALLOC_LOCK 外层 CAS 失败计数须为零（零争用基线）"
    );

    // ③：DAIF 恢复向。I 位当哨兵（见 [`daif_i_sentinel_on`]）：解蔽 I 位后入口 DAIF 只差
    // I 位，守卫置位之后须按快照写回——留在屏蔽态（不恢复）或换成别的值即红。
    let d_sent = unsafe { daif_i_sentinel_on() };
    let d_f = irq_save();
    assert_eq!(d_f, daif0 & !(1 << 7), "HEAP：哨兵前置——解蔽 I 位后的 DAIF 须只差 I 位");
    {
        let b = try_box(0u64).expect("HEAP：try_box（DAIF 恢复向）");
        drop(b);
    }
    assert_eq!(
        irq_save(),
        d_f,
        "HEAP：一次分配加释放前后 DAIF 须守恒（ALLOC_LOCK 守卫恢复入口 DAIF——I 位哨兵）"
    );
    // SAFETY: 实参是同窗 irq_save 的快照。
    unsafe { daif_i_sentinel_off(d_sent) };
    assert_eq!(irq_save(), daif0, "HEAP：样本全程 DAIF 须与入口相等");
}

// ==== Vmar：Vmar::Drop 改接 TableIrqSaveGuard ====

/// `Vmar::Drop` 守卫样本（F0-3 笔记 Decision 第 1 项的 Drop 半边）：照 `test_aspace`
/// 建一枚 root Vmar 并 eager 映一页，两种入口锁态各 drop 一次。① 未持 KL（boot/ktest
/// 直构的释放点，IRQ 解蔽态——哨兵解蔽了 I 位）——drop 后 `kl_held` 为假、DAIF 与入口
/// 相等、`ALLOC_LOCK` 不在手；② KL 已在身（SVC 类与 `ht_drain_flush` 的释放点，守卫须
/// 退化：不取也不放）——外层守卫窗内 drop 后 KL 仍在身，外层守卫退出后 KL 放净、DAIF 与
/// 入口相等。VMO 须晚于 Vmar 落（Drop 清账时 `Region.vmo` 仍活，mapcnt 归零后
/// `Vmo::drop` 才还帧）——块内局部变量按声明逆序析构，故 VMO 先声明。牙：KL 在身入口
/// 不放外层 KL、换成非重入的裸取锁即自旋（突变靴两条在案），加上 DAIF 恢复向（I 位
/// 哨兵，见 [`daif_i_sentinel_on`]：入口解蔽、守卫置位之后须写回解蔽态）。`kern_acquire`
/// 入口的解蔽态断言守的是「取锁之前先屏蔽」，守卫在取锁前已置位，咬不到。
fn vmar_drop_guard() {
    use alloc::boxed::Box;
    use berry_hal_aarch64::irq_save;
    use berry_hal_aarch64::kern_lock::{irq_enabled, kern_acquire_irqsave_reentrant, kl_held};
    use berry_mm::va::PAGE_SIZE;
    use crate::aspace::{alloc_asid, USER_VA};
    use crate::mm::{alloc_lock_held, frames};
    use crate::vmar::{Perm, Vmar};
    use crate::vmo::Vmo;

    assert!(!kl_held(), "VMAR：样本入口 KL 不得在身");
    assert!(!irq_enabled(), "VMAR：样本须在 IRQ 屏蔽态跑（ktest 窗契约）");
    assert!(!alloc_lock_held(), "VMAR：样本入口 ALLOC_LOCK 不得在身");
    let daif0 = irq_save();
    // I 位哨兵（见 heap_alloc_lock 的 ③）：两个入口的 Drop 前后 DAIF 须与「只差 I 位」
    // 的入口值相等——守卫置位之后不按快照写回即红。
    let d_sent = unsafe { daif_i_sentinel_on() };
    let d_f = irq_save();
    assert_eq!(d_f, daif0 & !(1 << 7), "VMAR：哨兵前置——解蔽 I 位后的 DAIF 须只差 I 位");

    // ① 未持 KL 入口：守卫物理取放 KL。
    {
        let mut vmo = Box::new({
            let mut v = Vmo::create(PAGE_SIZE).expect("VMAR：装 VMO");
            v.commit(frames(), 0, PAGE_SIZE).expect("VMAR：commit 私有页");
            v
        });
        let mut vmar = Vmar::new_root(frames(), alloc_asid()).expect("VMAR：建 root Vmar");
        vmar.map(frames(), &mut vmo, USER_VA, 0, PAGE_SIZE, Perm::Rw)
            .expect("VMAR：map 私有页");
        assert_ne!(vmar.asid(), 0, "VMAR：root Vmar 的 ASID 须非零");
    }
    assert!(!kl_held(), "VMAR：未持 KL 入口的 Drop 返回后 KL 须已放");
    assert!(!alloc_lock_held(), "VMAR：未持 KL 入口的 Drop 返回后 ALLOC_LOCK 须不在手");
    assert_eq!(
        irq_save(),
        d_f,
        "VMAR：未持 KL 入口的 Drop 前后 DAIF 须与入口相等"
    );

    // ② KL 在身入口：守卫退化，不取不放。
    {
        let _outer = kern_acquire_irqsave_reentrant();
        assert!(kl_held(), "VMAR：外层守卫窗内须持 KL");
        {
            let mut vmo = Box::new({
                let mut v = Vmo::create(PAGE_SIZE).expect("VMAR：装 VMO（KL 在身）");
                v.commit(frames(), 0, PAGE_SIZE).expect("VMAR：commit 私有页（KL 在身）");
                v
            });
            let mut vmar = Vmar::new_root(frames(), alloc_asid()).expect("VMAR：建 root Vmar（KL 在身）");
            vmar.map(frames(), &mut vmo, USER_VA, 0, PAGE_SIZE, Perm::Rw)
                .expect("VMAR：map 私有页（KL 在身）");
            assert_ne!(vmar.asid(), 0, "VMAR：root Vmar 的 ASID 须非零（KL 在身）");
        }
        assert!(
            kl_held(),
            "VMAR：KL 在身入口的 Drop 返回后外层 KL 须仍在身（守卫只放所取之锁）"
        );
        assert!(!alloc_lock_held(), "VMAR：KL 在身入口的 Drop 返回后 ALLOC_LOCK 须不在手");
    }
    assert!(!kl_held(), "VMAR：外层守卫退出后 KL 须已放");
    assert_eq!(
        irq_save(),
        d_f,
        "VMAR：KL 在身入口的 Drop 前后 DAIF 须与入口相等"
    );
    // SAFETY: 实参是同窗 irq_save 的快照。
    unsafe { daif_i_sentinel_off(d_sent) };
    assert_eq!(irq_save(), daif0, "VMAR：样本全程 DAIF 须与入口相等");
}

// ==== committed 水位：连续阶块 VMO 按账本页数入账、随实还页出账 ====

/// 连续阶块 VMO 创建即全页登记，按账本页数计入 committed 水位（口径见
/// `VMO_COMMITTED_PAGES` 注：不是 2^order 整阶块）；映射已登记页不提交新页，水位不动；
/// ① 无映射被放掉时整阶归还伙伴分配器，水位精确回到基线；
/// ② 带部分映射被放掉时整阶归还臂不走（`contig_drop_block` 返 `None`），因伙伴分配器
/// 按整阶登记、拆调 order-0 必返 `OrderMismatch` 实际 0 页归还，故 Wave 0 起不再伪减
/// 水位——整块如实留在账上（`c0 + 2`）。Vmar 在样本尾故意泄漏：它的区间引用已放掉的
/// VMO，不能再析构。样本静默。
fn contiguous_vmo_watermark() {
    use alloc::boxed::Box;
    use berry_mm::va::PAGE_SIZE;
    use crate::aspace::{alloc_asid, USER_VA};
    use crate::vmar::{Perm, Vmar};
    use crate::vmo::{committed_pages, Vmo};

    let c0 = committed_pages();
    // ① 无映射连续阶块 VMO：创建 +2、放掉整阶归还精确回落到 c0。
    {
        let vmo_clean = Box::new(
            Vmo::create_contiguous_global(2 * PAGE_SIZE).expect("CONTIG：装两页连续 VMO（净放臂）"),
        );
        assert_eq!(committed_pages(), c0 + 2, "CONTIG：净放臂创建须 +2：c0={c0}");
        drop(vmo_clean);
    }
    assert_eq!(
        committed_pages(),
        c0,
        "CONTIG：无映射连续 VMO 放掉后水位须整阶回落到基线：c0={c0}"
    );

    // ② 带部分映射连续阶块 VMO：不可拆还 order-0，整块保守滞留、水位如实保持 c0 + 2。
    let mut vmar = Box::new(Vmar::new_root_global(alloc_asid()).expect("CONTIG：建 root Vmar"));
    {
        let mut vmo = Box::new(
            Vmo::create_contiguous_global(2 * PAGE_SIZE).expect("CONTIG：装两页连续 VMO"),
        );
        assert_eq!(
            committed_pages(),
            c0 + 2,
            "CONTIG：连续 VMO 创建即全页登记，须按账本页数进水位（少计即红）：c0={c0}"
        );
        vmar
            .map_global(&mut vmo, USER_VA, 0, PAGE_SIZE, Perm::Rw)
            .expect("CONTIG：映首页");
        assert_eq!(committed_pages(), c0 + 2, "CONTIG：已登记页的映射不提交新页，水位不动");
        assert_eq!(vmo.page_pa(1).is_some(), true, "CONTIG：第二页创建即有后备");
        // 带部分映射放掉：整阶归还臂不走、亦不拆成 order-0（buddy 拒 OrderMismatch），
        // 实还 0 页，水位诚实维持 c0 + 2。
        drop(vmo);
    }
    assert_eq!(
        committed_pages(),
        c0 + 2,
        "CONTIG：带映射放掉连续 VMO 不可拆还 order-0，水位须如实保持 c0+2：c0={c0}"
    );
    core::mem::forget(vmar);
}

// ==== ALLOC 取侧：VMO 锁版提交与归还的 committed 水位 ====

/// 锁版 `Vmo::commit_global` 与 `Vmo::decommit_global` 的水位样本（补全计划「恢复
/// ALLOC_LOCK 取侧」在默认面的牙——遥测 memstat 的 `committed_pages` 域经系统调用
/// 提交的页从这两处计数）。契约三条：① 水位随账——提交两页恰增 2、归还一页恰减 1，
/// 重复提交已提交页不动（幂等，口径与裸版 `commit`/`decommit` 相同）；② 证走锁
/// ——`commit_global` 提交两页至少取 `ALLOC_LOCK` 两次（这条路零堆操作，计数干净；
/// 退回裸口即计数不前进）；③ 锁往返不留残；④ `Vmo::drop` 随实还页逐页回落水位——
/// 块尾放掉还剩一页账的 VMO 后，水位回到入口值（销毁不回落即遥测 memstat 的
/// `committed_pages` 对已销毁 VMO 永久多计）。样本静默。
fn commit_global_watermark() {
    use berry_mm::va::PAGE_SIZE;
    use crate::mm::{alloc_acquires, alloc_lock_held};
    use crate::vmo::{committed_pages, Vmo};

    assert!(!alloc_lock_held(), "VMO：样本入口 ALLOC_LOCK 不得在身（更早路径漏放）");
    let c0 = committed_pages();
    {
        let mut vmo = Vmo::create(2 * PAGE_SIZE).expect("VMO：装两页 VMO");
        let a0 = alloc_acquires();
        vmo.commit_global(0, 2 * PAGE_SIZE).expect("VMO：commit_global 两页");
        let c1 = committed_pages();
        assert_eq!(
            c1,
            c0 + 2,
            "VMO：commit_global 提交两页后 committed 水位须增 2（锁版提交的页须计入水位）：c0={c0} c1={c1}"
        );
        let a1 = alloc_acquires();
        assert!(
            a1 >= a0 + 2,
            "VMO：commit_global 提交两页须至少取 ALLOC_LOCK 两次（锁版的牙——退回裸口则计数不前进）：a0={a0} a1={a1}"
        );
        assert!(vmo.page_pa(1).is_some(), "VMO：commit_global 后第 1 页须有后备 PA");
        // 幂等：已提交页跳过，水位不动。
        vmo.commit_global(0, 2 * PAGE_SIZE).expect("VMO：commit_global 重提交");
        assert_eq!(
            committed_pages(),
            c1,
            "VMO：commit_global 重提交已提交页后 committed 水位须不变（幂等）"
        );
        vmo.decommit_global(PAGE_SIZE, PAGE_SIZE).expect("VMO：decommit_global 一页");
        let c2 = committed_pages();
        assert_eq!(
            c2,
            c1 - 1,
            "VMO：decommit_global 归还一页后 committed 水位须减 1：c1={c1} c2={c2}"
        );
        assert!(vmo.page_pa(1).is_none(), "VMO：decommit_global 后第 1 页须无后备 PA");
        assert!(!alloc_lock_held(), "VMO：锁版提交与归还返回后 ALLOC_LOCK 须已放");
    }
    // 块尾 VMO 已放：还剩的第 0 页账随 `Vmo::drop` 实还，水位回到入口值。
    assert_eq!(
        committed_pages(),
        c0,
        "VMO：带一页账的 VMO 放掉后 committed 水位须回到入口值（Vmo::drop 随实还页逐页回落）：c0={c0} c3={}",
        committed_pages()
    );
    assert!(!alloc_lock_held(), "VMO：Vmo::drop 返回后 ALLOC_LOCK 须已放");
}

// ==== ALLOC 取侧：锁版孪生确实经 ALLOC_LOCK 出帧 ====

/// 四个锁版孪生入口各走一次，用帧窗计数钉住「出帧经 `ALLOC_LOCK`」：`new_root_global`
/// 出表根帧（1 个帧窗）、`map_global` 出 L2 与 L3 两张中间表（2 个）、`supply_page_global`
/// 提交一页并建两张中间表（3 个）、`vdso::map_into_global` 出一张 L3（1 个——vDSO 页与
/// 样本里的 demand 区间同落 L2[1]）。数的是
/// `with_frames` 的取锁次数（`alloc_frame_wins`）而不是取锁总数——锁版 `map_global` 首次
/// 映页时 `regions` 的预留走堆、同样取 `ALLOC_LOCK`，混进总计数就会替帧源顶数。读数取在
/// ktest 单核屏蔽窗，期间只有本样本推进它。VMO 先声明（逆序析构：Vmar 先落，清账时
/// `Region.vmo` 仍活）。样本静默。调用点一侧的牙在 [`syscall_call_sites_take_alloc_lock`]。
fn global_twins_take_alloc_lock() {
    use alloc::boxed::Box;
    use berry_hal_aarch64::kern_lock::kl_held;
    use berry_mm::va::PAGE_SIZE;
    use crate::aspace::{alloc_asid, USER_VA};
    use crate::mm::{alloc_frame_wins, alloc_lock_held};
    use crate::vmar::{Perm, Vmar};
    use crate::vmo::Vmo;

    assert!(!kl_held(), "GLOBAL：样本入口 KL 不得在身");
    assert!(!alloc_lock_held(), "GLOBAL：样本入口 ALLOC_LOCK 不得在身（更早路径漏放）");
    const VA_DEMAND: usize = 0x5200_0000;
    let mut vmo = Box::new(Vmo::create(PAGE_SIZE).expect("GLOBAL：装 eager VMO"));
    let mut vmo_d = Box::new(Vmo::create_demand(PAGE_SIZE).expect("GLOBAL：装 demand VMO"));

    let w = alloc_frame_wins();
    let mut vmar = Vmar::new_root_global(alloc_asid()).expect("GLOBAL：new_root_global");
    assert_eq!(
        alloc_frame_wins(),
        w + 1,
        "GLOBAL：new_root_global 须开一个帧窗出表根帧（退回裸帧源则帧窗计数不前进）：w={w}"
    );

    vmo.commit_global(0, PAGE_SIZE).expect("GLOBAL：commit_global 一页（eager 映射的前置）");
    let w = alloc_frame_wins();
    vmar.map_global(&mut vmo, USER_VA, 0, PAGE_SIZE, Perm::Rw)
        .expect("GLOBAL：map_global");
    assert_eq!(
        alloc_frame_wins(),
        w + 2,
        "GLOBAL：map_global 须开两个帧窗出 L2、L3 中间表帧（退回裸帧源则帧窗计数不前进）：w={w}"
    );

    vmar.map_demand(&mut vmo_d, VA_DEMAND, 0, PAGE_SIZE, Perm::UserRw)
        .expect("GLOBAL：map_demand");
    let w = alloc_frame_wins();
    vmar.supply_page_global(VA_DEMAND).expect("GLOBAL：supply_page_global");
    assert_eq!(
        alloc_frame_wins(),
        w + 3,
        "GLOBAL：supply_page_global 须开三个帧窗（提交一页、建 L2 与 L3）：w={w}"
    );
    assert!(vmo_d.page_pa(0).is_some(), "GLOBAL：supply_page_global 后页须有后备 PA");
    // 幂等：已供给的页再供给是零动作，不出帧、不开帧窗。
    vmar.supply_page_global(VA_DEMAND).expect("GLOBAL：supply_page_global 重供给");
    assert_eq!(alloc_frame_wins(), w + 3, "GLOBAL：重供给已供给的页须零动作（不开帧窗）");

    let w = alloc_frame_wins();
    crate::vdso::map_into_global(&mut vmar).expect("GLOBAL：vdso::map_into_global");
    // `VDSO_VA`（0x4800_0000）与上面的 `VA_DEMAND` 同落 L2[1]，中间表已在了——只出 L3。
    assert_eq!(
        alloc_frame_wins(),
        w + 1,
        "GLOBAL：vdso::map_into_global 须开一个帧窗出 L3 中间表帧（退回裸帧源则帧窗计数不前进）：w={w}"
    );

    assert!(!alloc_lock_held(), "GLOBAL：四个锁版入口返回后 ALLOC_LOCK 须已放");
    assert!(!kl_held(), "GLOBAL：四个锁版入口返回后 KL 须不在身");
}

// ==== ALLOC 取侧：运行期调用点走的是锁版 ====

/// 运行期的帧操作入口是系统调用。三号在 ktest 窗经 `svc` 直调各走一次——
/// `sys_vmo_commit`（开一个帧窗出页）、`sys_vmar_map`（两个帧窗建 L2、L3）、
/// `sys_vmo_decommit`（一个帧窗还页）——调用点若退回裸口 `mm::frames()`，孪生函数本体
/// 照旧带锁、上一枚样本照绿，只有这里红。样本没走到的运行期调用点（`sys_process_create`、
/// 缺页探针的供给臂等）由 `tools/alloc-gate.sh` 文本门守——运行期文件里不许出现裸口；
/// lockdep 只查取锁次序，不查缺锁。句柄表与 VA 同 `test_syscall` 的 E 段。样本静默。
fn syscall_call_sites_take_alloc_lock() {
    use berry_mm::va::PAGE_SIZE;
    use crate::handle::{KernelObj, RIGHT_MANAGE, RIGHT_MAP};
    use crate::mm::alloc_frame_wins;
    use crate::syscall::{
        bootstrap_table, NR_HANDLE_CLOSE, NR_VMAR_MAP, NR_VMAR_UNMAP, NR_VMO_COMMIT,
        NR_VMO_CREATE, NR_VMO_DECOMMIT,
    };
    use crate::vmar::Vmar;
    use super::{svc4, svc6};

    let mut out: u64 = 0;
    assert_eq!(
        svc6(
            NR_VMO_CREATE as u64,
            PAGE_SIZE as u64,
            0,
            core::ptr::addr_of_mut!(out) as u64,
            0,
            0,
            0
        ),
        0,
        "CALLSITE：vmo_create"
    );
    let hv = out as u32;
    assert_ne!(hv, 0, "CALLSITE：vmo_create 须回填非零 handle");

    let w = alloc_frame_wins();
    assert_eq!(
        svc6(NR_VMO_COMMIT as u64, hv as u64, 0, PAGE_SIZE as u64, 0, 0, 0),
        0,
        "CALLSITE：vmo_commit"
    );
    assert_eq!(
        alloc_frame_wins(),
        w + 1,
        "CALLSITE：sys_vmo_commit 须开一个帧窗出页（调用点退回裸口则帧窗计数不前进）：w={w}"
    );

    let ht = bootstrap_table();
    let hvm = ht
        .insert(
            KernelObj::Vmar(
                Vmar::new_root_global(crate::aspace::alloc_asid())
                    .expect("CALLSITE：建 root Vmar（ktest 可信语境）"),
            ),
            RIGHT_MAP | RIGHT_MANAGE,
        )
        .expect("CALLSITE：insert root vmar");
    // SAFETY: 出参落本样本的内核栈局部变量，活过调用。
    let mut va: u64 = crate::aspace::USER_VA as u64;
    let w = alloc_frame_wins();
    assert_eq!(
        svc6(
            NR_VMAR_MAP as u64,
            hvm as u64,
            hv as u64,
            0,
            core::ptr::addr_of_mut!(va) as u64,
            PAGE_SIZE as u64,
            3,
        ),
        0,
        "CALLSITE：vmar_map"
    );
    assert_eq!(
        alloc_frame_wins(),
        w + 2,
        "CALLSITE：sys_vmar_map 须开两个帧窗建 L2、L3 中间表（调用点退回裸口则帧窗计数不前进）：w={w}"
    );
    assert_eq!(
        svc6(
            NR_VMAR_UNMAP as u64,
            hvm as u64,
            crate::aspace::USER_VA as u64,
            PAGE_SIZE as u64,
            0,
            0,
            0
        ),
        0,
        "CALLSITE：vmar_unmap"
    );
    let w = alloc_frame_wins();
    assert_eq!(
        svc6(NR_VMO_DECOMMIT as u64, hv as u64, 0, PAGE_SIZE as u64, 0, 0, 0),
        0,
        "CALLSITE：vmo_decommit"
    );
    assert_eq!(
        alloc_frame_wins(),
        w + 1,
        "CALLSITE：sys_vmo_decommit 须开一个帧窗还页（调用点退回裸口则帧窗计数不前进）：w={w}"
    );
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hv as u64, 0, 0), 0, "CALLSITE：close 已 decommit VMO");
    assert_eq!(svc4(NR_HANDLE_CLOSE as u64, hvm as u64, 0, 0), 0, "CALLSITE：close root vmar");
}

// ==== TLBS：模板立即数与 TLBS_DATA_VA 同值 ====

/// 解码钉每靴必过：`user::user_tlbc_code` 取出 `__user_tlbc` 时对拍模板里写死 VA 的四个字
/// 与按 `TLBS_DATA_VA` 现算的编码。此前它只在带 `opt/berry/tlbs` 键的双核靴里走到——那条
/// 路不进任何 CI lane，模板与常量单改一侧在全部自动面上零执行。这里调一次即把钉子挪进
/// 每靴的 ktest；noktest 靴由 `rust_main` 在 ktest 窗后另调一次。样本静默。
fn tlbs_template_pin() {
    assert!(
        !crate::user::user_tlbc_code().is_empty(),
        "TLBS：canary 子模板不得为空"
    );
}
