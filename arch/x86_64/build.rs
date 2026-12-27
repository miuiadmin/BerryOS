// 链接脚本经绝对路径注入（用户态 bins 同款：`-C link-arg` 相对路径随
// CWD 漂移，绝对路径才稳）；rerun-if 全列 = link-x86.ld + 自身源。
// 注意：这里没有也不该有 -zmax-page-size=4096——那是 aarch64 lld 把
// PT_LOAD 对齐抬到 64K 的坑；x86-64 lld 默认 max-page-size 就是 4096。
fn main() {
    if std::env::var_os("CARGO_FEATURE_BSH_START").is_some() {
        assert!(std::env::var_os("CARGO_FEATURE_MINI_SHELL").is_none());
        for key in ["BERRY_X86_BSH_ELF", "BERRY_X86_BSH_MAP"] {
            println!("cargo:rerun-if-env-changed={key}");
            let file = std::env::var(key).expect("use tools/check-bsh-x86.sh --boot");
            println!("cargo:rerun-if-changed={file}");
        }
        let map = std::fs::read_to_string(std::env::var("BERRY_X86_BSH_MAP").unwrap()).unwrap();
        for (symbol, key) in [("__berry_x86_process_exit", "EXIT"), ("BERRY_MAIN_TP", "TP"),
                              ("BERRY_ARGV", "ARGV"), ("_start", "ENTRY"),
                              ("__berry_x86_channel_send", "SEND"),
                              ("__berry_x86_channel_recv", "RECV"),
                              ("__berry_x86_object_wait_one", "WAIT"),
                ("__berry_x86_guest_spawn", "SPAWN"),
                ("__berry_x86_guest_programs", "PROGRAMS"),
                ("__berry_x86_guest_fb", "FB"),
                ("__berry_x86_clock_read", "CLOCK"),
                ("__berry_x86_thread_sleep", "SLEEP"),
                ("__berry_x86_archive_list", "ARCHIVE_LIST"),
                ("__berry_x86_archive_read", "ARCHIVE_READ"),
                ("__berry_x86_guest_spawn_capture", "SPAWN_CAPTURE"),
                ("__berry_x86_capture_read", "CAPTURE_READ"),
                ("__berry_x86_stdin_load", "STDIN_LOAD"),
                ("__berry_x86_ramfs_list", "RAMFS_LIST"),
                ("__berry_x86_ramfs_read", "RAMFS_READ"),
                ("__berry_x86_ramfs_write", "RAMFS_WRITE"),
                ("__berry_x86_ramfs_remove", "RAMFS_REMOVE"),
                ("__berry_x86_env_load", "ENV_LOAD"),
                ("__berry_x86_clock_date", "CLOCK_DATE"),
                ("__berry_x86_blk_info", "BLK_INFO"),
                ("__berry_x86_blk_rw", "BLK_RW"),
                ("__berry_x86_ipc", "IPC")] {
            if key == "WAIT" && std::env::var_os("CARGO_FEATURE_BSH_INPUT").is_none() {
                continue;
            }
            // The pipe-enabled product shell spawns only through the capturing
            // stub, so its link no longer carries the direct spawn stub.
            if key == "SPAWN" && std::env::var_os("CARGO_FEATURE_BSH_PIPE").is_some() {
                continue;
            }
            if matches!(key, "SPAWN" | "PROGRAMS" | "FB") && std::env::var_os("CARGO_FEATURE_BSH_EXEC").is_none() {
                continue;
            }
            if matches!(key, "CLOCK" | "SLEEP") && std::env::var_os("CARGO_FEATURE_BSH_CLOCK").is_none() {
                continue;
            }
            if matches!(key, "ARCHIVE_LIST" | "ARCHIVE_READ")
                && std::env::var_os("CARGO_FEATURE_BSH_ARCHIVE").is_none()
            {
                continue;
            }
            if matches!(key, "SPAWN_CAPTURE" | "CAPTURE_READ" | "STDIN_LOAD")
                && std::env::var_os("CARGO_FEATURE_BSH_PIPE").is_none()
            {
                continue;
            }
            if key.starts_with("RAMFS_") && std::env::var_os("CARGO_FEATURE_BSH_RAMFS").is_none() {
                continue;
            }
            if key == "ENV_LOAD" && std::env::var_os("CARGO_FEATURE_BSH_ENV").is_none() {
                continue;
            }
            if key == "CLOCK_DATE" && std::env::var_os("CARGO_FEATURE_BSH_CLOCK").is_none() {
                continue;
            }
            if key.starts_with("BLK_") && std::env::var_os("CARGO_FEATURE_BSH_BLK").is_none() {
                continue;
            }
            if key == "IPC" && std::env::var_os("CARGO_FEATURE_BSH_IPC").is_none() {
                continue;
            }
            if matches!(key, "SEND" | "RECV") && std::env::var_os("CARGO_FEATURE_BSH_STDIO").is_none() {
                continue;
            }
            let mut matches = map.lines().filter(|l| l.split_whitespace().last() == Some(symbol));
            let value = matches
                .next()
                .unwrap_or_else(|| panic!("missing x86 bsh symbol {symbol} ({key})"))
                .split_whitespace()
                .next()
                .unwrap();
            assert!(matches.next().is_none());
            let addr = u64::from_str_radix(value, 16).unwrap();
            println!("cargo:rustc-env=BERRY_BSH_{key}={addr}");
        }
    }
    if std::env::var_os("CARGO_FEATURE_MINI_SHELL").is_some() {
        for key in ["BERRY_X86_ECHO_ELF", "BERRY_X86_UPPER_ELF"] {
            println!("cargo:rerun-if-env-changed={key}");
            println!(
                "cargo:rerun-if-changed={}",
                std::env::var(key).expect("use just image-x86-shell")
            );
        }
        println!("cargo:rerun-if-env-changed=BERRY_X86_SHELL_ELF");
        let elf = std::env::var("BERRY_X86_SHELL_ELF").expect("use just image-x86-shell");
        println!("cargo:rerun-if-changed={elf}");
    }
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-arg=-T{dir}/link-x86.ld");
    println!("cargo:rerun-if-changed={dir}/link-x86.ld");
    println!("cargo:rerun-if-changed={dir}/src/main.rs");

    // Build a private copy from source, not from the staged EFI archive. The
    // checker must not inherit the kernel's LTO/profile or call kernel code.
    for file in ["probe_user.rs", "probe_abi.S", "user_roundtrip.S",
                 "../../../user/berry-sys/src/x86_wire.rs", "../../../user/berry-sys/src/x86_exit.S"] {
        println!("cargo:rerun-if-changed={dir}/src/{file}");
    }
    let obj = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("probe_user.o");
    let status = std::process::Command::new(std::env::var_os("RUSTC").unwrap())
        .args([
            "--edition=2021",
            "--target=x86_64-unknown-none",
            "--crate-type=lib",
            "--emit=obj",
        ])
        .args(["-Copt-level=2", "-Cpanic=abort", "src/probe_user.rs", "-o"])
        .arg(&obj)
        .status()
        .expect("compile x86 user probe");
    assert!(status.success(), "x86 user probe build failed");
    println!("cargo:rustc-link-arg={}", obj.display());
}
