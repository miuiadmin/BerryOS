//! berry-spawngeo host 单测：交给内核去读的源缓冲的先触页（纵深防御）。
//! 语义源 = berry-exec `spawn_rootfs_elf`：`stdin_feed` 整片经 `send_retry`
//! 交给内核 `copy_from_user`，内核以 `access_ok` 逐页走查、缺叶即拒且不替
//! 用户态缺页；demand 装载的调用方里从没被用户态自己读过的 `.rodata` 页
//! （独占一页的喂料字面量）第一次用就是被内核读，必拒。`name`、`args`、
//! `env` 三类先被用户态拷进栈上 blob 才交内核（内核读的是 blob），对它们
//! 先触页是纵深防御、不承重。本文件钉住：`SpawnSources` 枚举 + 只读形
//! [`prefault_read_each_page`] 对四类源逐页、按序、跨页两页都触、空片零页、
//! 只读不改。

use berry_spawngeo::{prefault_read_each_page, prefault_sources, SpawnSources};

const PG: usize = 4096;

/// 记录 `prefault_sources` 触过的页地址序列。
fn touched(src: &SpawnSources<'_>) -> Vec<usize> {
    let mut v = Vec::new();
    let n = prefault_sources(src, |pa| v.push(pa));
    assert_eq!(n, v.len(), "返回的页数须等于 touch 被调的次数");
    v
}

/// 独立算一片跨的页集（页首地址升序）——测试侧的期望值不借被测的几何函数。
fn expect_pages(addr: usize, len: usize) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }
    let first = addr & !(PG - 1);
    let last = (addr + len - 1) & !(PG - 1);
    (first..=last).step_by(PG).collect()
}

#[test]
fn every_source_is_touched_in_spawn_order() {
    let name = b"bin/bsh".to_vec();
    let a0 = b"--no-selftest".to_vec();
    let a1 = b"--color=never".to_vec();
    let e0 = b"HOME=/".to_vec();
    let feed = b"echo berryterm\nuname\n".to_vec();
    let args = [a0.as_slice(), a1.as_slice()];
    let env = [e0.as_slice()];
    let src = SpawnSources { name: &name, args: &args, env: &env, stdin_feed: Some(&feed) };
    let got = touched(&src);
    let mut want = expect_pages(name.as_ptr() as usize, name.len());
    for s in [&a0, &a1, &e0, &feed] {
        want.extend(expect_pages(s.as_ptr() as usize, s.len()));
    }
    assert_eq!(got, want, "name → args → env → stdin_feed 逐片逐页、地址升序");
    // 四类源都至少触了一页（任何一类被漏掉都会让序列短于期望——上面已断言）。
    assert!(got.len() >= 4);
}

#[test]
fn a_source_straddling_two_pages_is_touched_on_both() {
    // 页尾起、跨到下一页的一片（berry-term 的喂料字面量落在页中段时同形）：
    // 两页都要触——只触首页时第二页仍缺叶，内核读仍 -EFAULT。
    let big = vec![0x5Au8; 3 * PG];
    let base = big.as_ptr() as usize;
    let off = PG - (base & (PG - 1)) + PG / 2; // 落在第二页的中段
    let feed = &big[off..off + PG]; // 从第二页中段起、长一页：跨第二、三页
    let empty: [&[u8]; 0] = [];
    let src = SpawnSources { name: b"", args: &empty, env: &empty, stdin_feed: Some(feed) };
    let got = touched(&src);
    let want = expect_pages(feed.as_ptr() as usize, feed.len());
    assert_eq!(want.len(), 2, "测试构造：喂料须跨两页");
    assert_eq!(got, want);
}

#[test]
fn absent_feed_and_empty_slices_touch_nothing() {
    let name = b"x".to_vec();
    let empty: [&[u8]; 0] = [];
    let src = SpawnSources { name: &name, args: &empty, env: &empty, stdin_feed: None };
    assert_eq!(touched(&src), expect_pages(name.as_ptr() as usize, 1));
    let src = SpawnSources { name: b"", args: &empty, env: &empty, stdin_feed: None };
    assert!(touched(&src).is_empty(), "全空源零页");
    let blank = [b"".as_slice()];
    let src = SpawnSources { name: b"", args: &blank, env: &blank, stdin_feed: Some(b"") };
    assert!(touched(&src).is_empty(), "空片（含空喂料）零页");
}

// —— 行为面：真读一遍（挥发读）——
//
// ① 只读形不写：只读映射（PROT_READ）的页上先触不崩（写形会 SIGSEGV）。
// ② 跨页真触：同 prefault.rs 的「自身再起一个测试进程」形——窗跨到 PROT_NONE
//    的第二页，读形先触到即访问故障信号终了；把读改成空循环则子正常退出，
//    父断言红。

#[cfg(unix)]
#[test]
fn read_touch_does_not_write_readonly_page() {
    use std::os::raw::{c_int, c_void};
    extern "C" {
        fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
        fn mprotect(addr: *mut c_void, len: usize, prot: c_int) -> c_int;
    }
    const PROT_READ: c_int = 1;
    const PROT_WRITE: c_int = 2;
    const MAP_PRIVATE: c_int = 0x02;
    // MAP_ANON 按宿主取值：macOS 是 0x1000，Linux 是 0x20（MAP_ANONYMOUS）。
    #[cfg(target_os = "macos")]
    const MAP_ANON: c_int = 0x1000;
    #[cfg(not(target_os = "macos"))]
    const MAP_ANON: c_int = 0x20;
    // SAFETY: 纯 libc 调用，实参即常量与下面自映的两页。
    unsafe {
        let base = mmap(std::ptr::null_mut(), 2 * PG, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
        assert!(!base.is_null(), "mmap 失败");
        for i in 0..2 * PG {
            (base as *mut u8).add(i).write_volatile(0x5A);
        }
        assert_eq!(mprotect(base, 2 * PG, PROT_READ), 0);
        prefault_read_each_page(base as usize, 2 * PG);
        for i in 0..2 * PG {
            assert_eq!((base as *const u8).add(i).read_volatile(), 0x5A, "只读先触不改内存");
        }
    }
}

const CHILD_ENV: &str = "BERRY_SPAWNGEO_READ_CHILD";
const CHILD_TEST: &str = "prefault_read_reaches_second_page_child";

#[cfg(unix)]
#[test]
fn prefault_read_reaches_second_page() {
    use std::os::unix::process::ExitStatusExt;
    use std::process::Command;
    let exe = std::env::current_exe().unwrap();
    let st = Command::new(exe)
        .args(["--exact", CHILD_TEST, "--nocapture"])
        .env(CHILD_ENV, "1")
        .status()
        .expect("再起测试进程失败");
    assert!(!st.success(), "子进程正常退出：跨页窗的第二页没被读到（读改成空循环的突变体面）");
    let sig = st.signal();
    assert!(
        sig == Some(11) || sig == Some(10),
        "子进程应以 SIGSEGV（11）或 SIGBUS（10）终了——第二页 PROT_NONE 被读；实得 signal={sig:?} code={:?}",
        st.code()
    );
}

#[cfg(unix)]
#[test]
fn prefault_read_reaches_second_page_child() {
    use std::os::raw::{c_int, c_void};
    if std::env::var_os(CHILD_ENV).is_none() {
        return; // 父侧（整批跑时本测试空过——行为由父测试断言）
    }
    const PROT_NONE: c_int = 0;
    const PROT_READ: c_int = 1;
    const PROT_WRITE: c_int = 2;
    const MAP_PRIVATE: c_int = 0x02;
    // MAP_ANON 按宿主取值：macOS 是 0x1000，Linux 是 0x20（MAP_ANONYMOUS）。
    #[cfg(target_os = "macos")]
    const MAP_ANON: c_int = 0x1000;
    #[cfg(not(target_os = "macos"))]
    const MAP_ANON: c_int = 0x20;
    extern "C" {
        fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
        fn mprotect(addr: *mut c_void, len: usize, prot: c_int) -> c_int;
        fn sysconf(name: c_int) -> i64;
    }
    // SAFETY: 纯 libc 调用，实参即常量与本进程自映的三页。
    unsafe {
        // _SC_PAGESIZE 的编号按宿主取值：macOS 是 29，Linux 是 30（29 在 glibc 上是
        // _SC_VERSION，读回来是 200809）。
        #[cfg(target_os = "macos")]
        let ps = sysconf(29) as usize;
        #[cfg(not(target_os = "macos"))]
        let ps = sysconf(30) as usize;
        assert!(ps >= 4096 && ps.is_power_of_two(), "宿主页大小 {ps}");
        let base = mmap(std::ptr::null_mut(), 3 * ps, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
        assert!(!base.is_null(), "mmap 失败");
        let win = base as usize + ps - 2048; // 跨第一、二页的 4096 窗
        assert_eq!(mprotect((base as usize + ps) as *mut c_void, ps, PROT_NONE), 0);
        prefault_read_each_page(win, 4096);
        panic!("prefault_read_each_page 没读到第二页（窗 {win:#x} 长 4096，宿主页 {ps:#x}）");
    }
}
