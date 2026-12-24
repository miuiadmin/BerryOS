//! CLI 壳——与 Python 版 main() 参数面/输出行对齐。换轨二刀（b 层 #8
//! 刀序第三位）已落：justfile image 配方切本件（先编后用 + cargo-target
//! 钉位纪律），Python mkimage.py 保模块面（gensourceindex import）+
//! CLI 对拍 oracle（test-host 挂双侧）。
//!
//! 用法：mkimage <out.img> --efi <EFI> --hello <hello.txt> --kernel <elf>
//!             --initrd <rootfs.cpio> [--size-mib N] [--key-hash <64hex>]
//!             [--source-instance <dir>] [--sign-key <sk> --trust-pk <pk>]
//!             [--manifest-name <name>] [--gpt]
//! 用法（x86_64 产品盘，2026-12-24）：mkimage <out.img> --arch x86_64 --gpt --efi <BOOTX64.EFI>
//!             --kernel <berry-x86> --rootfs <rootfs.cpio> [--size-mib N] [--manifest-name <name>]
//!             三件套 /EFI/BOOT/BOOTX64.EFI + /KERNEL.ELF + /ROOTFS.CPI（UEFI SimpleFileSystem
//!             读盘，berrydump x86_handoff 约定）；拒 --hello/--initrd/--kernel-b/--initrd-b/
//!             --sign-key/--trust-pk；几何 = size + 16MiB keymeta + 1MiB GPT 尾。
//! 自检：mkimage --selftest（走 cargo test，tools/mkimage——纯面全在 lib
//!       + tests/selftest.rs 挂 test-host，bin 面只做分发）。

use std::process::ExitCode;

fn usage_fail(msg: &str) -> ExitCode {
    eprintln!("mkimage: {msg}");
    eprintln!("用法：mkimage <out.img> --efi <BERRYBOOT.EFI> --hello <hello.txt> --kernel <kernel.elf> --initrd <rootfs.cpio> [--size-mib N] [--key-hash <64hex>] [--source-instance <dir>] [--sign-key <sk> --trust-pk <pk>] [--manifest-name <name>] [--gpt] [--arch x86_64 --rootfs <rootfs.cpio>]");
    ExitCode::from(2)
}

/// berry-sign 二进制发现（Python _find_berry_sign 同款语义——同步义务：
/// env BERRY_SIGN → 构建产物候选两 CARGO_TARGET_DIR 惯用位 × debug/release）。
fn find_berry_sign(root: &std::path::Path) -> Option<std::path::PathBuf> {
    if let Ok(env) = std::env::var("BERRY_SIGN") {
        let p = std::path::Path::new(&env);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    for tdir in ["user/cargo-target", "target-cargo"] {
        for profile in ["debug", "release"] {
            let cand = root
                .join(tdir)
                .join("aarch64-apple-darwin")
                .join(profile)
                .join("berry-sign");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// 仓库根发现（exe 路径上溯 + CWD 兜底——mkcpio find_repo_root 同款）。
fn find_repo_root() -> Option<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        dirs.extend(exe.ancestors().map(|p| p.to_path_buf()));
    }
    if let Ok(cwd) = std::env::current_dir() {
        dirs.extend(cwd.ancestors().map(|p| p.to_path_buf()));
    }
    dirs.into_iter().find(|d| d.join(".git").exists())
}

/// 对镜像关键件签名（--sign-key 产线半边）：berry-sign sign-raw <sk>
/// <kernel>（stdout 64B 裸二进制——零临时文件）→ 几何门。berry-sign
/// 不可得 = loud 拒（签名面不静默）。
fn sign_kernel_raw(root: &std::path::Path, sk: &str, kernel: &str) -> Result<Vec<u8>, String> {
    let bs = find_berry_sign(root);
    let Some(bs) = bs else {
        return Err(
            "berry-sign 不可得（设 BERRY_SIGN 或先 CARGO_TARGET_DIR=<隔离目录> cargo build \
             --manifest-path user/Cargo.toml -p berry-crypto --bin berry-sign \
             --target aarch64-apple-darwin）"
                .to_string(),
        );
    };
    let out = std::process::Command::new(&bs)
        .args(["sign-raw", sk, kernel])
        .output()
        .map_err(|e| format!("执行 {} 失败：{e}", bs.display()))?;
    if !out.status.success() {
        let msg = if out.stderr.is_empty() { &out.stdout } else { &out.stderr };
        return Err(format!(
            "sign-raw 拒：{}",
            String::from_utf8_lossy(msg).trim()
        ));
    }
    mkimage::sign_face_puts(&out.stdout, &[0u8; mkimage::TRUSTPK_LEN])
        .map(|_| out.stdout)
        .map_err(|e| e.to_string())
}

/// G0 刀 1：BOOTCTL 工厂默认件 52B（与 berry-slot BootControl::factory()
/// .to_bytes() 逐字节一致——slot crate 测试钉板对拍面）。

/// IEEE CRC32（与 berry-slot::crc32 同算法——工厂件一致性钉板依赖）。

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--selftest") {
        // 钉板五步纪律：selftest 面挂 just test-host（cargo test），bin 入口
        // 与 Python CLI 同形（selftest_guard 契约面：声明 --selftest 即须有
        // 接线行，本件接线 = cargo test 行）。
        eprintln!("mkimage: --selftest 走 cargo test（tools/mkimage，tests/selftest.rs）");
        return ExitCode::SUCCESS;
    }
    let mut out: Option<&str> = None;
    let mut efi: Option<&str> = None;
    let mut hello: Option<&str> = None;
    let mut kernel: Option<&str> = None;
    let mut initrd: Option<&str> = None;
    let mut size_mib = mkimage::DEFAULT_SIZE_MIB;
    let mut gpt = false;
    let mut key_hash: Option<String> = None;
    let mut source_instance: Option<&str> = None;
    let mut sign_key: Option<&str> = None;
    let mut trust_pk: Option<&str> = None;
    let mut manifest_name: Option<&str> = None;
    let mut kernel_b: Option<&str> = None;
    let mut initrd_b: Option<&str> = None;
    // x86_64 产品盘入口（2026-12-24）：--arch x86_64 须配 --gpt，三件套
    // /EFI/BOOT/BOOTX64.EFI + /KERNEL.ELF + /ROOTFS.CPI（UEFI SimpleFileSystem
    // 读盘，berrydump x86_handoff 约定）；aarch64 缺省路径字节零漂移。
    let mut arch: Option<&str> = None;
    let mut rootfs: Option<&str> = None;
    let mut i = 0;
    fn need<'a>(flag: &str, args: &'a [String], i: &mut usize) -> Result<&'a str, String> {
        *i += 1;
        args.get(*i)
            .map(String::as_str)
            .ok_or_else(|| format!("{flag} 需要一个参数"))
    }
    fn flag_of<'a>(v: &'a Option<&'a str>, name: &str) -> Result<&'a str, String> {
        v.ok_or_else(|| {
            format!("造盘需 out + --efi/--hello/--kernel/--initrd 四件套（缺 {name} 即 loud）")
        })
    }
    while i < args.len() {
        match args[i].as_str() {
            "--gpt" => gpt = true,
            "--efi" => match need("--efi", &args, &mut i) {
                Ok(v) => efi = Some(v),
                Err(e) => return usage_fail(&e),
            },
            "--hello" => match need("--hello", &args, &mut i) {
                Ok(v) => hello = Some(v),
                Err(e) => return usage_fail(&e),
            },
            "--kernel" => match need("--kernel", &args, &mut i) {
                Ok(v) => kernel = Some(v),
                Err(e) => return usage_fail(&e),
            },
            "--initrd" => match need("--initrd", &args, &mut i) {
                Ok(v) => initrd = Some(v),
                Err(e) => return usage_fail(&e),
            },
            "--rootfs" => match need("--rootfs", &args, &mut i) {
                Ok(v) => rootfs = Some(v),
                Err(e) => return usage_fail(&e),
            },
            "--arch" => match need("--arch", &args, &mut i) {
                Ok(v) => arch = Some(v),
                Err(e) => return usage_fail(&e),
            },
            "--size-mib" => match need("--size-mib", &args, &mut i).map(|v| v.parse::<usize>()) {
                Err(e) => return usage_fail(&e),
                Ok(Err(_)) => return usage_fail("--size-mib 须正整数"),
                Ok(Ok(n)) => size_mib = n,
            },
            "--key-hash" => {
                let v = match need("--key-hash", &args, &mut i) {
                    Ok(v) => v,
                    Err(e) => return usage_fail(&e),
                };
                match mkimage::parse_key_hash(v) {
                    Ok(h) => key_hash = Some(h),
                    Err(e) => {
                        eprintln!("{e}");
                        return ExitCode::from(1);
                    }
                }
            }
            "--source-instance" => match need("--source-instance", &args, &mut i) {
                Ok(v) => source_instance = Some(v),
                Err(e) => return usage_fail(&e),
            },
            "--sign-key" => match need("--sign-key", &args, &mut i) {
                Ok(v) => sign_key = Some(v),
                Err(e) => return usage_fail(&e),
            },
            "--trust-pk" => match need("--trust-pk", &args, &mut i) {
                Ok(v) => trust_pk = Some(v),
                Err(e) => return usage_fail(&e),
            },
            "--kernel-b" => match need("--kernel-b", &args, &mut i) {
                Ok(v) => kernel_b = Some(v),
                Err(e) => return usage_fail(&e),
            },
            "--initrd-b" => match need("--initrd-b", &args, &mut i) {
                Ok(v) => initrd_b = Some(v),
                Err(e) => return usage_fail(&e),
            },
            "--manifest-name" => match need("--manifest-name", &args, &mut i) {
                Ok(v) => manifest_name = Some(v),
                Err(e) => return usage_fail(&e),
            },
            f if f.starts_with("--") => return usage_fail(&format!("未知旗标 {f}")),
            f if out.is_none() => out = Some(f),
            f => return usage_fail(&format!("多余位置参数 {f}")),
        }
        i += 1;
    }
    // 四件套必选面（缺一即 loud——Python ap.error 同形）。
    let out = match flag_of(&out, "out") {
        Ok(v) => v,
        Err(e) => return usage_fail(&e),
    };
    let x86 = match arch {
        None | Some("aarch64") => false,
        Some("x86_64") => true,
        Some(other) => {
            return usage_fail(&format!("--arch 只认 aarch64|x86_64（got {other}）"));
        }
    };
    if x86 {
        if !gpt {
            return usage_fail("--arch x86_64 须配 --gpt（x86 产品盘 = GPT/FAT32 raw，UEFI 读 ESP）");
        }
        for (name, present) in [("--hello", hello.is_some()), ("--initrd", initrd.is_some()),
                                ("--kernel-b", kernel_b.is_some()), ("--initrd-b", initrd_b.is_some()),
                                ("--sign-key", sign_key.is_some()), ("--trust-pk", trust_pk.is_some())] {
            if present {
                return usage_fail(&format!("--arch x86_64 不接受 {name}（x86 三件套：--efi/--kernel/--rootfs）"));
            }
        }
    } else if rootfs.is_some() {
        return usage_fail("--rootfs 只随 --arch x86_64（aarch64 四件套走 --initrd）");
    }
    let efi = match flag_of(&efi, "--efi") {
        Ok(v) => v,
        Err(e) => return usage_fail(&e),
    };
    let kernel = match flag_of(&kernel, "--kernel") {
        Ok(v) => v,
        Err(e) => return usage_fail(&e),
    };
    let (hello, initrd) = if x86 {
        let _ = hello;
        let _ = initrd;
        (None, None)
    } else {
        (Some(flag_of(&hello, "--hello")), Some(flag_of(&initrd, "--initrd")))
    };
    let (hello, initrd) = match (hello, initrd) {
        (Some(Ok(h)), Some(Ok(i))) => (h, i),
        (Some(Err(e)), _) | (_, Some(Err(e))) => return usage_fail(&e),
        _ => ("" , ""),
    };
    let rootfs = if x86 {
        match flag_of(&rootfs, "--rootfs") {
            Ok(v) => Some(v),
            Err(e) => return usage_fail(&e),
        }
    } else {
        None
    };

    // 成对执法（半装签名镜像 = BerryBoot 验签面静默半装态，注入口炸好过
    // 设备侧兜底行）。
    if sign_key.is_some() != trust_pk.is_some() {
        return usage_fail("--sign-key 与 --trust-pk 须成对（半装签名镜像拒产——BerryBoot sig: half 降级的产线对应物）");
    }

    let Some(root) = find_repo_root() else {
        eprintln!("mkimage: FAIL: 找不到仓库根（exe/CWD 上溯无 .git——platform_revision 取值需仓库树）");
        return ExitCode::from(1);
    };
    // V9（PR ≡ level 刀）：platform_revision 无 CLI 覆盖位——单源读
    // tools/abi.toml [platform].level。u32 域守卫在 build_manifest。
    let pr = match mkimage::platform_level(&root) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };

    let mut puts: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    let mut nbytes = 0usize;
    let x86_rootfs = rootfs.unwrap_or("");
    let pieces: Vec<(&str, &[u8])> = if x86 {
        vec![(efi, b"/EFI/BOOT/BOOTX64.EFI".as_slice()),
             (kernel, b"/KERNEL.ELF".as_slice()),
             (x86_rootfs, b"/ROOTFS.CPI".as_slice())]
    } else {
        vec![
        (efi, b"/EFI/BOOT/BOOTAA64.EFI".as_slice()),
        (hello, b"/HELLO.TXT".as_slice()),
        // G0 刀 1 双槽模式：A 槽也走槽名（KERNELA.ELF）——slot crate
        // arbitrate 槽 0 返此名；旧单槽盘（无 --kernel-b）仍写 KERNEL.ELF。
        (kernel, if kernel_b.is_some() { b"/KERNELA.ELF".as_slice() } else { b"/KERNEL.ELF".as_slice() }),
        (initrd, if kernel_b.is_some() { b"/INITRDA.BIN".as_slice() } else { b"/INITRD.BIN".as_slice() }),
        ]
    };
    for (local, fat_path) in pieces {
        match std::fs::read(local) {
            Ok(data) => {
                nbytes += data.len();
                puts.push((fat_path.to_vec(), data));
            }
            Err(e) => {
                eprintln!("mkimage: FAIL: 读 {local}：{e}");
                return ExitCode::from(1);
            }
        }
    }
    // G0 刀 1：B 槽+控制块双副本工厂件（--kernel-b 缺席=旧单槽盘零漂移；
    // 在席时 --initrd-b 亦须在席——半装 B 槽拒产）。
    if let Some(kb) = kernel_b {
        let ib = match initrd_b {
            Some(v) => v,
            None => return usage_fail("--kernel-b 在席须 --initrd-b（半装 B 槽拒产）"),
        };
        for (local, fat_path) in [(kb, b"/KERNELB.ELF".as_slice()), (ib, b"/INITRDB.BIN".as_slice())] {
            match std::fs::read(local) {
                Ok(data) => {
                    nbytes += data.len();
                    puts.push((fat_path.to_vec(), data));
                }
                Err(e) => {
                    eprintln!("mkimage: FAIL: 读 {local}：{e}");
                    return ExitCode::from(1);
                }
            }
        }
        // 工厂默认：A pri=15 tries=3 successful=1；B pri=14 tries=3 successful=0
        // （试用期）；boot_count=0 双副本同值——读侧确定性取副本 1。
        let ctl = mkimage::bootctl_factory();
        puts.push((b"/BOOTCTL1.DAT".to_vec(), ctl.to_vec()));
        puts.push((b"/BOOTCTL2.DAT".to_vec(), ctl.to_vec()));
        nbytes += ctl.len() * 2;
    }

    // P2 挂接：源实例两件（缺省缺席——四件套字节零漂移）。
    if let Some(si) = source_instance {
        match mkimage::load_source_instance(si) {
            Ok(extra) => {
                for (p, d) in extra {
                    nbytes += d.len();
                    puts.push((p, d));
                }
            }
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(1);
            }
        }
    }
    // P3 挂接：boot 期验签两件（缺省双缺席零漂移）。
    if let Some(sk) = sign_key {
        let pk_path = trust_pk.unwrap();
        let sig = match sign_kernel_raw(&root, sk, kernel) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("mkimage: FAIL: {e}");
                return ExitCode::from(1);
            }
        };
        let pk = match mkimage::read_trust_pk(pk_path) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(1);
            }
        };
        match mkimage::sign_face_puts(&sig, &pk) {
            Ok(extra) => {
                for (p, d) in extra {
                    nbytes += d.len();
                    puts.push((p, d));
                }
            }
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(1);
            }
        }
    }

    let (layout, result) = if gpt {
        ("gpt+fat32+keymeta, +1MiB GPT tail", mkimage::build_gpt_image(&puts, size_mib))
    } else {
        ("mbr+fat16+keymeta", mkimage::build_image(&puts, size_mib))
    };
    let (img, geo) = match result {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    if let Err(e) = std::fs::write(out, &img) {
        eprintln!("mkimage: FAIL: 写 {out}：{e}");
        return ExitCode::from(1);
    }
    let manifest = match mkimage::build_manifest(&puts, key_hash.as_deref(), pr) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let mf_name = match mkimage::manifest_file_name(manifest_name) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let manifest_path = std::path::Path::new(out).with_file_name(mf_name);
    if let Err(e) = std::fs::write(&manifest_path, &manifest) {
        eprintln!("mkimage: FAIL: 写 {path}：{e}", path = manifest_path.display());
        return ExitCode::from(1);
    }
    let vol_sectors = mkimage::volume_sectors(size_mib);
    let meta_lba = mkimage::PART_LBA + vol_sectors;
    let si_note = source_instance.map(|s| format!(" source_instance={s}")).unwrap_or_default();
    println!(
        "mkimage: ok {out} {}B ({layout}, {size_mib}+16MiB) part=lba{}+{}s \
         meta=lba{}+{}s clusters={} used={} fat={}x{} spc={} files={} bytes={}{}",
        img.len(),
        mkimage::PART_LBA,
        vol_sectors,
        meta_lba,
        mkimage::META_SECTORS,
        geo.clusters,
        geo.next_clus - 2,
        geo.fat_sz,
        mkfat::NUM_FATS,
        geo.spc,
        puts.len(),
        nbytes,
        si_note,
    );
    println!(
        "mkimage: manifest {path} {}B entries={} key_hash={} platform_revision={} signed={}",
        manifest.len(),
        puts.len(),
        key_hash.as_deref().unwrap_or("none"),
        pr,
        if sign_key.is_some() { "on" } else { "off" },
        path = manifest_path.display(),
    );
    // 件 5：产链尾整盘哈希行——供 CI/审计对拍（黄金格式 img: sha256=<64hex>）。
    println!("img: sha256={}", mkimage::sha256_hex(&img));
    ExitCode::SUCCESS
}
