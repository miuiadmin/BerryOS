//! 链接脚本 + 页大小注入 + 内嵌子镜像依赖声明（G-eco-b 两遍构建的 seam：
//! pass 1 先产 `user/userbins/{echo,talker,thrchild,dpgp}.bin`，pass 2 才编本
//! crate）。`rerun-if-changed` 显式列全（含四张子镜像）：任何一条都会让
//! cargo 的默认「包内文件变更即重跑」被替换掉，缺列 = 改子镜像不重编
//! svcmgr。
//!
//! 链接旗**仅 none target 发射**：host 单测构建（`cargo test --lib --target
//! <host>`——本包 lib 的单测腿，GUI 根修第二轮后半补刀 SX-3 起）走 clang，
//! `-T` 与 `-zmax-page-size` 是 lld 专用旗，混入即链接失败（berry-verify
//! build.rs 同款门控）。
// The build uses only privileged roles from the shared table.
#[allow(dead_code)]
#[path = "src/preloads.rs"]
mod preloads;

fn pin_boot_apps(dir: &str) {
    use std::{fs, path::Path};
    let mut pins = Vec::new();
    for (id, _, _) in preloads::PRELOADS {
        let path = Path::new(dir)
            .join("../../userbins/app")
            .join(format!("{id}.bap"));
        println!("cargo:rerun-if-changed={}", path.display());
        let bytes = fs::read(&path)
            .unwrap_or_else(|e| panic!("{}: {e}; run just build-user", path.display()));
        assert!(!bytes.is_empty(), "empty privileged package {id}");
        pins.push(berry_crypto::sha256::digest(&bytes));
    }
    let out = std::env::var_os("OUT_DIR").unwrap();
    fs::write(Path::new(&out).join("boot-pins.rs"), format!("{pins:?}")).unwrap();
}

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let target = std::env::var("TARGET").unwrap();
    // The musl cross-check compiles the same supervisor binary and its pins;
    // only the actual flat image uses our freestanding linker script.
    if matches!(target.as_str(), "aarch64-unknown-none" | "aarch64-unknown-linux-musl") {
        pin_boot_apps(&dir);
    }
    if target == "aarch64-unknown-none" {
        println!("cargo:rustc-link-arg=-T{dir}/link-user.ld");
        println!("cargo:rustc-link-arg=-zmax-page-size=4096");
    }
    println!("cargo:rerun-if-changed={dir}/link-user.ld");
    println!("cargo:rerun-if-changed={dir}/src");
    println!("cargo:rerun-if-changed={dir}/Cargo.toml");
    println!("cargo:rerun-if-changed={dir}/../../userbins/echo.bin");
    println!("cargo:rerun-if-changed={dir}/../../userbins/talker.bin");
    println!("cargo:rerun-if-changed={dir}/../../userbins/thrchild.bin");
    println!("cargo:rerun-if-changed={dir}/../../userbins/dpgp.bin");
    println!("cargo:rerun-if-changed={dir}/src/hexyl-plain.bin");
}
