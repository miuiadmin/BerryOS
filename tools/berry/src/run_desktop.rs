//! ARM64 desktop product run-directory producer.
//!
//! This is the host-side producer for the 6.x-b closed loop.  It deliberately
//! reuses the existing product recipe, `cpio_filter`/`mkimage` fixture tooling,
//! `qemu::spawn_image`, and the serial chardev shape used by desktop smoke.  A
//! reload run is a non-production UserDebug fixture: the explicit
//! `etc/dev-loop-debug` marker and `etc/dev-loop-profile` are the existing
//! APP_RELOAD gate, not a new wire or production sentinel.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::error::{BerryError, Result};
use crate::net::Endpoint;
use crate::qemu;
use crate::run_dir::{RunDir, Tail};

const RICH_PRODUCT: &str = "qemu-virt-rich";
const SCHEMA: &str = "berry.run-desktop.v1";
const READY_MARKER: &str = "bsh> ";
const RELOAD_ARMED_MARKER: &str = "dev-loop: profile armed transport=rootfs-reemit";

/// The exact profile text consumed by the existing ARM64 bsh fixture hook.
/// Keeping the marker as a shell `echo` makes the armed state observable on the
/// same serial stream as `bsh> ` without inventing a second transport.
pub const RELOAD_PROFILE: &str = "echo APP_RELOAD armed\n";

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
}

fn run_command(root: &Path, program: &str, args: &[&str]) -> Result<()> {
    let status = Command::new(program)
        .current_dir(root)
        .env("CARGO_TARGET_DIR", "cargo-target")
        .env("RUSTC_WRAPPER", "")
        .args(args)
        .status()
        .map_err(|e| BerryError::device(format!("run-desktop: spawn {program}: {e}")))?;
    if !status.success() {
        return Err(BerryError::device(format!(
            "run-desktop: {program} exited with {status}"
        )));
    }
    Ok(())
}

fn command_output(root: &Path, program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .current_dir(root)
        .env("CARGO_TARGET_DIR", "cargo-target")
        .env("RUSTC_WRAPPER", "")
        .args(args)
        .output()
        .map_err(|e| BerryError::device(format!("run-desktop: spawn {program}: {e}")))?;
    if !output.status.success() {
        return Err(BerryError::device(format!(
            "run-desktop: {program} exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn product_image(root: &Path, product: &str) -> PathBuf {
    root.join("out/products")
        .join(product)
        .join(format!("berryos-{product}.img"))
}

fn ensure_product(root: &Path, product: &str, force_rebuild: bool) -> Result<PathBuf> {
    let image = product_image(root, product);
    if force_rebuild || !image.is_file() {
        // The explicit build leg is intentional: product images must never
        // inherit a kernel ELF from a shared target directory.
        run_command(root, "just", &["build"])?;
        run_command(root, "just", &["image-product", product])?;
    }
    if !image.is_file() {
        return Err(BerryError::env(format!(
            "run-desktop: product image missing after build: {}",
            image.display()
        )));
    }
    Ok(image)
}

fn make_fixture(root: &Path, run: &Path) -> Result<PathBuf> {
    let source = run.join("reload-fixture.bui.toml");
    let output = run.join("reload-fixture.bui");
    // This is the same tiny BUI1 fixture shape used by the existing ARM64
    // dev-loop smoke.  The resulting bytes are copied into the image and kept
    // in the run directory so `reload-assert` can reuse the exact candidate.
    fs::write(
        &source,
        "[[node]]\nkind=\"root\"\nlabel=\"Berry Run\"\n[[node]]\nkind=\"text\"\nlabel=\"Reload Fixture\"\n",
    )?;
    let output_status = Command::new("python3")
        .current_dir(root)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .args([
            "-B",
            "tools/mkbui.py",
            "pack",
            &source.display().to_string(),
            "-o",
            &output.display().to_string(),
        ])
        .status()
        .map_err(|e| BerryError::device(format!("run-desktop: spawn mkbui: {e}")))?;
    if !output_status.success() || !output.is_file() {
        return Err(BerryError::protocol(
            "run-desktop: mkbui rejected the APP_RELOAD fixture",
        ));
    }
    Ok(output)
}

fn mkimage_binary(root: &Path) -> Result<PathBuf> {
    let host = command_output(root, "rustc", &["--print", "host-tuple"])?;
    let local = root
        .join("cargo-target")
        .join(&host)
        .join("release/mkimage");
    if !local.is_file() {
        run_command(
            root,
            "cargo",
            &[
                "build",
                "--locked",
                "--release",
                "--manifest-path",
                "tools/mkimage/Cargo.toml",
                "--target",
                &host,
            ],
        )?;
    }
    if local.is_file() {
        Ok(local)
    } else {
        Err(BerryError::env(format!(
            "run-desktop: mkimage binary missing: {}",
            local.display()
        )))
    }
}

fn debug_image(root: &Path, run: &Path, product: &str) -> Result<(PathBuf, PathBuf)> {
    // Build the signed product first.  The debug image is a derived
    // non-production fixture, while the signed product remains the immutable
    // base artifact recorded in run metadata.
    let base_image = ensure_product(root, product, true)?;
    let rootfs = root.join("rootfs.cpio");
    if !rootfs.is_file() {
        return Err(BerryError::env(format!(
            "run-desktop: rootfs.cpio missing after product build: {}",
            rootfs.display()
        )));
    }
    let fixture = make_fixture(root, run)?;
    let marker = run.join("dev-loop-debug");
    let profile = run.join("dev-loop-profile");
    fs::write(&marker, b"BerryOS APP_RELOAD UserDebug fixture v1\n")?;
    fs::write(&profile, RELOAD_PROFILE.as_bytes())?;
    let initrd = run.join("rootfs-reload-debug.cpio");
    let filter = Command::new("python3")
        .current_dir(root)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .args([
            "-B",
            "tools/cpio_filter.py",
            &rootfs.display().to_string(),
            &initrd.display().to_string(),
            "--remove",
            "bin/gfxdemo",
            "--add",
            &format!("etc/dev-loop-debug={}", marker.display()),
            "--add",
            &format!("etc/dev-loop-profile={}", profile.display()),
            "--add",
            &format!("etc/APPDEMO.BUI={}", fixture.display()),
        ])
        .status()
        .map_err(|e| BerryError::device(format!("run-desktop: spawn cpio_filter: {e}")))?;
    if !filter.success() || !initrd.is_file() {
        return Err(BerryError::protocol(
            "run-desktop: cpio_filter failed to create APP_RELOAD rootfs",
        ));
    }
    let efi = root.join("bootloader/berryboot/out/BERRYBOOT.EFI");
    let hello = root.join("bootloader/berryboot/hello.txt");
    if !efi.is_file() || !hello.is_file() {
        return Err(BerryError::env(
            "run-desktop: BerryBoot EFI artifacts missing after product build",
        ));
    }
    let kernel = command_output(root, "bash", &["tools/paths.sh", "kernel"])?;
    let kernel = PathBuf::from(kernel);
    if !kernel.is_file() {
        return Err(BerryError::env(format!(
            "run-desktop: kernel ELF missing: {}",
            kernel.display()
        )));
    }
    let mkimage = mkimage_binary(root)?;
    let image = run.join(format!("berryos-{product}-reload-debug.img"));
    let status = Command::new(&mkimage)
        .current_dir(root)
        .env("CARGO_TARGET_DIR", "cargo-target")
        .env("RUSTC_WRAPPER", "")
        .args([
            image.display().to_string(),
            "--gpt".to_string(),
            "--efi".to_string(),
            efi.display().to_string(),
            "--hello".to_string(),
            hello.display().to_string(),
            "--kernel".to_string(),
            kernel.display().to_string(),
            "--initrd".to_string(),
            initrd.display().to_string(),
            "--size-mib".to_string(),
            "96".to_string(),
        ])
        .status()
        .map_err(|e| BerryError::device(format!("run-desktop: spawn mkimage: {e}")))?;
    if !status.success() || !image.is_file() {
        return Err(BerryError::device(
            "run-desktop: mkimage failed to create reload-debug image",
        ));
    }
    Ok((image, base_image))
}

fn wait_ready(
    serial: &Path,
    child: &mut Child,
    timeout: Duration,
    reload_debug: bool,
) -> Result<String> {
    let mut tail = Tail::open(serial);
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        tail.read_new();
        let ready = tail.contains(READY_MARKER);
        let armed = !reload_debug || tail.contains(RELOAD_ARMED_MARKER);
        if ready && armed {
            return Ok(tail.tail_text(16 * 1024));
        }
        if let Some(status) = child.try_wait()? {
            return Err(BerryError::device(format!(
                "run-desktop: QEMU exited ({status}) before desktop readiness"
            ))
            .with_hint(format!("serial tail:\n{}", tail.tail_text(4000))));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Err(BerryError::timeout(format!(
        "run-desktop: timed out waiting for {}{}",
        READY_MARKER,
        if reload_debug {
            " and APP_RELOAD armed marker"
        } else {
            ""
        }
    ))
    .with_hint(format!("serial tail:\n{}", tail.tail_text(4000))))
}

fn stop_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn write_meta(run: &Path, value: Value) -> Result<()> {
    fs::write(
        run.join("run-desktop.json"),
        serde_json::to_vec_pretty(&value)?,
    )?;
    Ok(())
}

/// Run one ARM64 desktop session and keep its serial socket available for
/// `berry dev reload-assert --run <dir>` until QEMU exits.
pub fn command(
    product: String,
    reload_debug: bool,
    keep: bool,
    accel_name: &str,
    memory: Option<u32>,
    timeout: Duration,
    json_mode: bool,
) -> Result<()> {
    if reload_debug && product != RICH_PRODUCT {
        return Err(BerryError::env(format!(
            "run-desktop: --reload-debug requires --product {RICH_PRODUCT}"
        )));
    }
    let root = repo_root();
    let mut run = RunDir::create("run-desktop", keep)?;
    let (image, base_image) = if reload_debug {
        match debug_image(&root, run.path(), &product) {
            Ok(v) => v,
            Err(e) => {
                run.keep_fail();
                return Err(e);
            }
        }
    } else {
        match ensure_product(&root, &product, false) {
            Ok(image) => (image.clone(), image),
            Err(e) => {
                run.keep_fail();
                return Err(e);
            }
        }
    };
    let qemu = qemu::Qemu::discover()?;
    let firmware = qemu::firmware()?;
    let vars = qemu::vars_store(run.path(), 64)?;
    let serial = run.file("serial.log");
    let serial_sock = run.file("serial.sock");
    let log = run.file("qemu.log");
    let vnc = Endpoint::Unix(run.file("vnc.sock"));
    let qmp = Endpoint::Unix(run.file("qmp.sock"));
    let accel = qemu::choose_accel(accel_name, false)?;
    let memory_mib = memory.unwrap_or(1024);
    let mode = Some("800x600@60");
    let mut child = match qemu::spawn_image(
        &qemu,
        &image,
        &firmware,
        &vars,
        &serial,
        &serial_sock,
        &log,
        &vnc,
        &qmp,
        accel,
        memory_mib,
        true,
        mode,
        None,
        "desktop",
        None,
        None,
        None,
    ) {
        Ok(child) => child,
        Err(e) => {
            run.keep_fail();
            return Err(e);
        }
    };
    let meta = json!({
        "schema": SCHEMA,
        "product": product,
        "reload_debug": reload_debug,
        "image": image,
        "base_signed_image": base_image,
        "kernel_from_tree": true,
        "accel": accel.as_arg(),
        "memory_mib": memory_mib,
        "serial_sock": serial_sock,
        "qemu_pid": child.id(),
    });
    write_meta(run.path(), meta.clone())?;
    if let Err(e) = wait_ready(&serial, &mut child, timeout, reload_debug) {
        stop_child(&mut child);
        run.keep_fail();
        return Err(e);
    }
    let serial_bytes = fs::read(&serial).unwrap_or_default();
    fs::write(
        run.file("serial.sha256"),
        format!("{}  serial.log\n", mkapp::cpio::sha256_hex(&serial_bytes)),
    )?;
    let receipt = json!({
        "schema": SCHEMA,
        "status": "PASS",
        "product": product,
        "reload_debug": reload_debug,
        "run": run.path(),
        "serial_sock": serial_sock,
        "serial_sha256": mkapp::cpio::sha256_hex(&serial_bytes),
        "ready": READY_MARKER,
        "armed": if reload_debug { Value::String(RELOAD_ARMED_MARKER.to_string()) } else { Value::Null },
        "qemu_pid": child.id(),
    });
    if json_mode {
        println!("{receipt}");
    } else {
        println!(
            "run-desktop: PASS run={} serial.sock={}",
            run.path().display(),
            run.file("serial.sock").display()
        );
    }
    if keep {
        run.keep();
    }
    // Keep the process attached to the live QEMU so a second host command can
    // use the serial socket.  The run directory remains until this loop ends.
    loop {
        if let Some(status) = child.try_wait()? {
            run.keep_fail();
            return Err(BerryError::device(format!(
                "run-desktop: QEMU exited after readiness ({status})"
            )));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Host-only self-test for CLI wiring and the existing fixture markers.
pub fn self_test(json_mode: bool) -> Result<()> {
    if !RELOAD_PROFILE.contains("APP_RELOAD armed") {
        return Err(BerryError::internal(
            "run-desktop self-test: armed marker missing",
        ));
    }
    let receipt = json!({
        "schema": SCHEMA,
        "status": "PASS",
        "mode": "self-test",
        "product": RICH_PRODUCT,
        "serial": "existing qemu serial chardev",
        "reload_gate": "etc/dev-loop-debug + etc/dev-loop-profile",
        "new_wire_types": false,
    });
    if json_mode {
        println!("{receipt}");
    } else {
        println!("run-desktop self-test: PASS");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_uses_existing_reload_marker_and_no_wire() {
        assert!(RELOAD_PROFILE.contains("APP_RELOAD armed"));
        assert!(!RELOAD_PROFILE.contains("wire"));
        assert!(product_image(Path::new("/tmp/root"), RICH_PRODUCT)
            .ends_with("out/products/qemu-virt-rich/berryos-qemu-virt-rich.img"));
    }

    #[test]
    fn ready_markers_are_existing_lines() {
        assert_eq!(READY_MARKER, "bsh> ");
        assert!(RELOAD_ARMED_MARKER.starts_with("dev-loop: profile armed"));
    }
}
