//! berry-spawngeo host 单测：先触页的页几何（GUI 根修第二轮）。语义源 =
//! berry-exec `prefault_pages`——内核 `copy_to_user` 逐页走查缺叶即拒、不替
//! 用户态缺页，spawn 前要把静态窗跨的每一页都触一遍。驳斥者实证过旧形
//! （按 4096 从缓冲起点切块、每块只触首字节）对不对齐的跨页窗漏触第二页。

use berry_spawngeo::prefault_each_page;

const PG: usize = 4096;

/// 收集触到的页地址序列。
fn pages(addr: usize, len: usize) -> Vec<usize> {
    let mut v = Vec::new();
    prefault_each_page(addr, len, |pa| v.push(pa));
    v
}

#[test]
fn unaligned_window_covers_every_page_it_straddles() {
    // berry-term 实址（带符号重建，驳斥者取证件 berry-term-window-addrs.txt）：
    // ELF_WIN 0x2778a0 跨页 0x277/0x278，PUMP_WIN 0x2788a0 跨页 0x278/0x279。
    // 旧形对这两扇只触 [0x277000] / [0x278000]（每扇漏第二页）。
    assert_eq!(pages(0x2778a0, 4096), vec![0x277000, 0x278000]);
    assert_eq!(pages(0x2788a0, 4096), vec![0x278000, 0x279000]);
    // 512B 窗页内不跨页：恰一页。
    assert_eq!(pages(0x2798a0, 512), vec![0x279000]);
    // bsh 实址：STEP_WIN 0x295ff0 跨页 0x295/0x296（末字节在 0x29600f）。
    assert_eq!(pages(0x295ff0, 512), vec![0x295000, 0x296000]);
}

#[test]
fn aligned_window_is_exactly_one_page() {
    // 页对齐的 4096 窗恰一页（end 恰页对齐不再多算）。
    assert_eq!(pages(0x278000, 4096), vec![0x278000]);
    // 页对齐的大窗：页数 = len/PG。
    assert_eq!(pages(0x100000, 3 * PG), vec![0x100000, 0x101000, 0x102000]);
}

#[test]
fn boundary_and_degenerate_forms() {
    // 末字节恰在页尾：窗 [x, 页尾] 整页——一页。
    assert_eq!(pages(0x277000, PG), vec![0x277000]);
    // 首字节在页尾、长 1：一页。
    assert_eq!(pages(0x277fff, 1), vec![0x277000]);
    // 首字节在页尾、长 2：跨两页。
    assert_eq!(pages(0x277fff, 2), vec![0x277000, 0x278000]);
    // 首字节在页首、长 1：一页。
    assert_eq!(pages(0x278000, 1), vec![0x278000]);
    // 空窗：零页。
    assert!(pages(0x2778a0, 0).is_empty());
    // 野值进位：零页（不回绕成巨范围）。
    assert!(pages(usize::MAX - 3, 8).is_empty());
    // 三页窗：页内偏移 0x800 起 2.5 页 → 3 页。
    assert_eq!(pages(0x277800, 2 * PG + PG / 2), vec![0x277000, 0x278000, 0x279000]);
}

#[test]
fn old_chunk_form_is_shown_missing_second_page() {
    // 对照钉板：旧形（从缓冲起点按 4096 切块、每块只触块首字节所在页）对
    // 跨页 4096 窗给出的页集——恰缺第二页。本测试把漏触面写死，防回退。
    let old_form = |addr: usize, len: usize| -> Vec<usize> {
        let mut v = Vec::new();
        let mut off = 0usize;
        while off < len {
            v.push((addr + off) & !(PG - 1));
            off += PG;
        }
        v
    };
    let old = old_form(0x2778a0, 4096);
    assert_eq!(old, vec![0x277000], "旧形只触首字节所在页");
    let new = pages(0x2778a0, 4096);
    assert!(new.iter().any(|&p| p == 0x278000), "新形触到第二页");
    assert!(old.iter().all(|p| new.contains(p)), "新形是旧形的超集");
}

// —— 行为面：真触一遍（挥发读写），第二页 PROT_NONE 时必须触到（SIGSEGV）——
//
// 单测进程不能让自己崩，用「自身再起一个测试进程」形：父测试以
// `--exact` 只跑子测试并置环境变量；子测试 mmap 三页、把窗放在两页交界
// （berry-term ELF_WIN/PUMP_WIN 跨页同形）、第二页 mprotect PROT_NONE 后走
// prefault_each_page 触页——触到第二页即访问故障信号（Linux SIGSEGV、macOS
// aarch64 SIGBUS）。父断言子以信号终了（没触到 = 子正常退出 0 或 panic 退出
// 101 = 漏触，测试红）。

const CHILD_ENV: &str = "BERRY_SPAWNGEO_PREFAULT_CHILD";
const CHILD_TEST: &str = "prefault_touch_reaches_second_page_child";

#[cfg(unix)]
#[test]
fn prefault_touch_reaches_second_page() {
    use std::os::unix::process::ExitStatusExt;
    use std::process::Command;
    let exe = std::env::current_exe().unwrap();
    let st = Command::new(exe)
        .args(["--exact", CHILD_TEST, "--nocapture"])
        .env(CHILD_ENV, "1")
        .status()
        .expect("再起测试进程失败");
    assert!(
        !st.success(),
        "子进程正常退出：跨页窗的第二页没被触到（漏触面回退）"
    );
    // PROT_NONE 页的访问故障：Linux x86_64/aarch64 = SIGSEGV（11）；macOS
    // aarch64 = SIGBUS（10）——驳斥者宿主复刻件实跑 rc 138。两者都算触到。
    let sig = st.signal();
    assert!(
        sig == Some(11) || sig == Some(10),
        "子进程应以 SIGSEGV（11）或 SIGBUS（10）终了——第二页 PROT_NONE 被触；实得 signal={sig:?} code={:?}",
        st.code()
    );
}

#[cfg(unix)]
#[test]
fn prefault_touch_reaches_second_page_child() {
    use std::os::raw::{c_int, c_void};
    if std::env::var_os(CHILD_ENV).is_none() {
        return; // 父侧（整批跑时本测试空过——行为由父测试断言）
    }
    const PROT_NONE: c_int = 0;
    const PROT_READ: c_int = 1;
    const PROT_WRITE: c_int = 2;
    const MAP_PRIVATE: c_int = 0x02;
    // 这两个常量按宿主取值：macOS 的 MAP_ANON 是 0x1000、_SC_PAGESIZE 编号 29；
    // Linux 两样都不同（MAP_ANONYMOUS = 0x20、_SC_PAGESIZE = 30——29 在 glibc 上是
    // _SC_VERSION，读回来是 200809，页大小断言当场红）。
    #[cfg(target_os = "macos")]
    const MAP_ANON: c_int = 0x1000;
    #[cfg(not(target_os = "macos"))]
    const MAP_ANON: c_int = 0x20;
    #[cfg(target_os = "macos")]
    const _SC_PAGESIZE: c_int = 29;
    #[cfg(not(target_os = "macos"))]
    const _SC_PAGESIZE: c_int = 30;
    extern "C" {
        fn mmap(
            addr: *mut c_void,
            len: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            off: i64,
        ) -> *mut c_void;
        fn mprotect(addr: *mut c_void, len: usize, prot: c_int) -> c_int;
        fn sysconf(name: c_int) -> i64;
    }
    // SAFETY: 纯 libc 调用，实参即下方的常量与本进程自映的三页。
    unsafe {
        let ps = sysconf(_SC_PAGESIZE) as usize;
        assert!(ps >= 4096 && ps.is_power_of_two(), "宿主页大小 {ps}");
        let base = mmap(
            std::ptr::null_mut(),
            3 * ps,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANON,
            -1,
            0,
        );
        assert!(!base.is_null(), "mmap 失败");
        // 窗 [ps-2048, ps+2048)：跨第一、二页——宿主页 16KiB 时偏移 0x3800，
        // 与 berry-term ELF_WIN 页内偏移 0x8a0 同为「跨页的 4096 窗」。
        let win = (base as usize + ps - 2048) as *mut c_void;
        assert_eq!(mprotect((base as usize + ps) as *mut c_void, ps, PROT_NONE), 0);
        prefault_each_page(win as usize, 4096, |pa| {
            // SAFETY: pa 是本进程自映范围内的页地址；第二页 PROT_NONE——触到即
            // SIGSEGV，正是本测试要证的事。
            core::ptr::write_volatile(pa as *mut u8, core::ptr::read_volatile(pa as *const u8));
        });
        // 走到这里 = 第二页没被触（旧形的行为）。
        panic!("prefault_each_page 没触到第二页（窗 {:#x} 长 4096，宿主页 {ps:#x}）", win as usize);
    }
}
