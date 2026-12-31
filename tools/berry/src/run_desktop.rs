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

use crate::dev_loop::{
    reload_fixture_member, ReloadSlot, APP_ID, APP_RELOAD_BINDING_SCHEMA, APP_RELOAD_FIXTURE_NAME,
    APP_RELOAD_GUEST_PATH, APP_RELOAD_INITRD_NAME, APP_RELOAD_TRANSPORT, RELOAD_SLOTS,
};
use crate::reload_assert::build_candidate;
use crate::error::{BerryError, Result};
use crate::net::Endpoint;
use crate::qemu;
use crate::run_dir::{RunDir, Tail};

const RICH_PRODUCT: &str = "qemu-virt-rich";
const SCHEMA: &str = "berry.run-desktop.v1";
const READY_MARKER: &str = "bsh> ";
const RELOAD_ARMED_MARKER: &str = "dev-loop: profile armed transport=rootfs-reemit";
/// Guest panic markers.  Once one of these is on serial, an expired boot
/// window is the guest's own verdict and never a reason to retry TCG.
const GUEST_PANIC_MARKERS: [&str; 2] = ["KERNEL PANIC", "EXC panic"];

/// Why one accelerator attempt did not reach desktop readiness.  Only the
/// host-side cases may retry the next candidate; a guest verdict is final.
enum NotReady {
    /// QEMU itself failed: a non-zero exit (or an I/O error) before readiness.
    Backend(BerryError),
    /// The guest already panicked on serial, or asked QEMU to exit (status 0).
    Guest(BerryError),
    /// The boot window expired with no guest verdict on serial.
    Window(BerryError),
}

impl NotReady {
    fn retryable(&self) -> bool {
        matches!(self, NotReady::Backend(_) | NotReady::Window(_))
    }

    fn into_error(self) -> BerryError {
        match self {
            NotReady::Backend(error) | NotReady::Guest(error) | NotReady::Window(error) => error,
        }
    }
}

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

fn prepare_sources(debug: bool, sources: &[PathBuf]) -> Result<Vec<Vec<u8>>> {
    if sources.len() > RELOAD_SLOTS.len() || (!debug && !sources.is_empty()) {
        return Err(BerryError::new(2, "run: --reload-source requires --reload-debug and at most two candidates"));
    }
    // Freeze caller bytes before an expensive build; never reread the source
    // after packing and silently attribute the ACK to a later edit.
    let mut candidates = Vec::new();
    for path in sources {
        let (bytes, _) = build_candidate(path)?;
        if candidates.contains(&bytes) {
            return Err(BerryError::protocol("run: reload sources produce identical BUI1 bytes"));
        }
        candidates.push(bytes);
    }
    Ok(candidates)
}

fn stage_sources(run: &Path, candidates: &[Vec<u8>]) -> Result<()> {
    if candidates.is_empty() {
        let source = run.join("reload-fixture.bui.toml");
        fs::write(&source,
            "[[node]]\nkind=\"root\"\nlabel=\"Berry Run\"\n[[node]]\nkind=\"text\"\nlabel=\"Reload Fixture\"\n")?;
        fs::write(run.join(APP_RELOAD_FIXTURE_NAME), build_candidate(&source)?.0)?;
    }
    for (slot, bytes) in RELOAD_SLOTS.iter().zip(candidates) {
        fs::write(run.join(slot.fixture), bytes)?;
    }
    Ok(())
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

fn debug_image(root: &Path, run: &Path, product: &str, slots: &[ReloadSlot]) -> Result<(PathBuf, PathBuf)> {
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
    let marker = run.join("dev-loop-debug");
    let profile = run.join("dev-loop-profile");
    fs::write(&marker, b"BerryOS APP_RELOAD UserDebug fixture v1\n")?;
    fs::write(&profile, RELOAD_PROFILE.as_bytes())?;
    let initrd = run.join(APP_RELOAD_INITRD_NAME);
    let mut filter = Command::new("python3");
    filter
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
        ]);
    for slot in slots {
        filter.arg("--add").arg(format!("{}={}", &slot.guest[1..], run.join(slot.fixture).display()));
    }
    let filter = filter.status()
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
) -> std::result::Result<String, NotReady> {
    let mut tail = Tail::open(serial);
    let deadline = Instant::now() + timeout;
    let tail_hint = |tail: &Tail| format!("serial tail:\n{}", tail.tail_text(4000));
    while Instant::now() < deadline {
        tail.read_new();
        let ready = tail.contains(READY_MARKER);
        let armed = !reload_debug || tail.contains(RELOAD_ARMED_MARKER);
        if let Some(marker) = GUEST_PANIC_MARKERS.iter().find(|marker| tail.contains(marker)) {
            return Err(NotReady::Guest(
                BerryError::device(format!(
                    "run-desktop: guest panic marker {marker:?} before desktop readiness"
                ))
                .with_hint(tail_hint(&tail)),
            ));
        }
        match child.try_wait() {
            Ok(None) => {}
            Ok(Some(status)) => {
                // Only a guest power-off (status 0) ends QEMU from the guest
                // side; any other status is QEMU failing on its own.
                let error = BerryError::device(format!(
                    "run-desktop: QEMU exited ({status}) before desktop readiness"
                ))
                .with_hint(tail_hint(&tail));
                return Err(if status.code() == Some(0) {
                    NotReady::Guest(error)
                } else {
                    NotReady::Backend(error)
                });
            }
            Err(e) => return Err(NotReady::Backend(e.into())),
        }
        if ready && armed {
            return Ok(tail.tail_text(16 * 1024));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Err(NotReady::Window(
        BerryError::timeout(format!(
            "run-desktop: timed out waiting for {}{}",
            READY_MARKER,
            if reload_debug {
                " and APP_RELOAD armed marker"
            } else {
                ""
            }
        ))
        .with_hint(tail_hint(&tail)),
    ))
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

/// Prove that the fixture beside a reload run is the byte sequence actually
/// packed at the guest path consumed by the ARM64 bsh rootfs adapter.  The
/// returned object is persisted in `run-desktop.json` and later checked again
/// by `reload-assert`; it is not a transfer mechanism or a permission grant.
pub(crate) fn make_reload_bindings(run: &Path, slots: &[ReloadSlot]) -> Result<Value> {
    let initrd_path = run.join(APP_RELOAD_INITRD_NAME);
    let initrd = fs::read(&initrd_path).map_err(|e| {
        BerryError::env(format!(
            "run-desktop: reload initrd missing before binding: {} ({e})",
            initrd_path.display()
        ))
    })?;
    let mut bindings = json!({});
    for slot in slots {
        let packed = reload_fixture_member(&initrd, slot.guest)
            .ok_or_else(|| BerryError::protocol(format!("run-desktop: missing or ambiguous {}", slot.guest)))?;
        let fixture = crate::bounded_file::read(&run.join(slot.fixture),
            berry_guiproto::app_reload::APP_RELOAD_PAYLOAD_MAX, "reload fixture")?;
        if packed != fixture.as_slice() || !berry_svcctl::validate_bui_tlv(packed) {
            return Err(BerryError::protocol("run-desktop: invalid or changed BUI1 member"));
        }
        let digest = mkapp::cpio::sha256_hex(packed);
        bindings[slot.binding] = json!({
            "schema": APP_RELOAD_BINDING_SCHEMA,
            "app": String::from_utf8_lossy(APP_ID),
            "guest_path": slot.guest,
            "fixture_path": slot.fixture,
            "initrd_path": APP_RELOAD_INITRD_NAME,
            "transport": APP_RELOAD_TRANSPORT,
            "adapter": "arm64-bsh-rootfs-cpio",
            "fixture_sha256": digest,
            "packed_sha256": digest,
            "packed": true,
        });
    }
    Ok(bindings)
}

/// Record the per-attempt outcome beside the kept logs even on a strict
/// failure, so an HVF attempt that was not retried stays diagnosable.
fn fail_run(run: &mut RunDir, accel_name: &str, attempts: &[Value], error: BerryError) -> BerryError {
    let _ = write_meta(
        run.path(),
        json!({
            "schema": SCHEMA,
            "status": "FAIL",
            "accel_requested": accel_name,
            "accel_attempts": attempts,
        }),
    );
    run.keep_fail();
    error
}

/// Run one ARM64 desktop session and keep its serial socket available for
/// `berry dev reload-assert --run <dir>` until QEMU exits.
pub fn command(
    product: String,
    reload_debug: bool,
    reload_sources: &[PathBuf],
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
    let candidates = prepare_sources(reload_debug, reload_sources)?;
    let slots = &RELOAD_SLOTS[..candidates.len().max(1)];
    let root = repo_root();
    let mut run = RunDir::create("run-desktop", keep)?;
    let (image, base_image) = if reload_debug {
        stage_sources(run.path(), &candidates)?;
        match debug_image(&root, run.path(), &product, slots) {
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
    let bindings = if reload_debug {
        match make_reload_bindings(run.path(), slots) {
            Ok(binding) => binding,
            Err(e) => {
                run.keep_fail();
                return Err(e);
            }
        }
    } else {
        Value::Null
    };
    let qemu = qemu::Qemu::discover()?;
    let firmware = qemu::firmware()?;
    let mut vars = qemu::vars_store(run.path(), 64)?;
    let serial = run.file("serial.log");
    let serial_sock = run.file("serial.sock");
    let log = run.file("qemu.log");
    let vnc = Endpoint::Unix(run.file("vnc.sock"));
    let qmp = Endpoint::Unix(run.file("qmp.sock"));
    let memory_mib = memory.unwrap_or(1024);
    let mode = Some("800x600@60");
    let candidates = qemu::accel_candidates(accel_name)?;
    let started_all = Instant::now();
    let mut attempts = Vec::new();
    let mut selected = None;
    let mut child = None;
    for (index, candidate) in candidates.iter().copied().enumerate() {
        if index > 0 {
            // The failed attempt's logs stay under its accelerator's name;
            // QEMU may have written UEFI variables or left Unix listeners from
            // that boot, so rebuild every other mutable input before TCG.
            let failed = candidates[index - 1].as_arg();
            for (file, name) in [(&serial, "serial"), (&log, "qemu")] {
                let dest = run.path().join(format!("{name}.failed-{failed}.log"));
                if let Err(e) = fs::rename(file, dest) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        return Err(fail_run(&mut run, accel_name, &attempts, e.into()));
                    }
                }
            }
            vars = qemu::vars_store(run.path(), 64)?;
            let _ = fs::remove_file(&serial_sock);
            if let Endpoint::Unix(path) = &vnc {
                let _ = fs::remove_file(path);
            }
            if let Endpoint::Unix(path) = &qmp {
                let _ = fs::remove_file(path);
            }
            if let Some(path) = qemu::inject_sock_path(&qmp) {
                let _ = fs::remove_file(path);
            }
        }
        let started = Instant::now();
        let spawned = qemu::spawn_image(
            &qemu,
            &image,
            &firmware,
            &vars,
            &serial,
            &serial_sock,
            &log,
            &vnc,
            &qmp,
            candidate,
            memory_mib,
            true,
            mode,
            None,
            "desktop",
            None,
            None,
            None,
        );
        let mut process = match spawned {
            Ok(process) => process,
            Err(e) => {
                let reason = e.to_string();
                attempts.push(json!({
                    "accelerator": candidate.as_arg(),
                    "status": "FAIL",
                    "wall_seconds": started.elapsed().as_secs_f64(),
                    "reason": reason,
                }));
                if index + 1 < candidates.len() {
                    eprintln!("berry run-desktop: accel={} failed; retrying tcg", candidate.as_arg());
                    continue;
                }
                return Err(fail_run(&mut run, accel_name, &attempts, e));
            }
        };
        match wait_ready(&serial, &mut process, timeout, reload_debug) {
            Ok(_) => {
                attempts.push(json!({
                    "accelerator": candidate.as_arg(),
                    "status": "PASS",
                    "wall_seconds": started.elapsed().as_secs_f64(),
                }));
                selected = Some(candidate);
                child = Some(process);
                break;
            }
            Err(failure) => {
                // Only a host-side failure or the boot window retries TCG; a
                // guest panic on serial is the guest's verdict and stays final.
                let retryable = failure.retryable();
                let error = failure.into_error();
                let reason = error.to_string();
                stop_child(&mut process);
                attempts.push(json!({
                    "accelerator": candidate.as_arg(),
                    "status": "FAIL",
                    "wall_seconds": started.elapsed().as_secs_f64(),
                    "reason": reason,
                }));
                if retryable && index + 1 < candidates.len() {
                    eprintln!("berry run-desktop: accel={} boot failed; retrying tcg", candidate.as_arg());
                    continue;
                }
                return Err(fail_run(&mut run, accel_name, &attempts, error));
            }
        }
    }
    let accel = selected.expect("accelerator candidate list must produce a result");
    let mut child = child.expect("successful accelerator attempt must return QEMU");
    let fallback_reason = attempts
        .iter()
        .find(|v| v.get("status").and_then(Value::as_str) == Some("FAIL"))
        .and_then(|v| v.get("reason"))
        .cloned();
    let meta = json!({
        "schema": SCHEMA,
        "product": product,
        "reload_debug": reload_debug,
        "image": image,
        "base_signed_image": base_image,
        "reload_binding": bindings["reload_binding"],
        "reload_next_binding": bindings["reload_next_binding"],
        "kernel_from_tree": true,
        "accel_requested": accel_name,
        "accel": accel.as_arg(),
        "accel_attempts": attempts,
        "accel_fallback": fallback_reason.is_some(),
        "accel_fallback_reason": fallback_reason,
        "accel_wall_seconds": started_all.elapsed().as_secs_f64(),
        "memory_mib": memory_mib,
        "serial_sock": serial_sock,
        "qemu_pid": child.id(),
    });
    write_meta(run.path(), meta.clone())?;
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
        "reload_binding": meta["reload_binding"].clone(),
        "reload_next_binding": meta["reload_next_binding"].clone(),
        "run": run.path(),
        "serial_sock": serial_sock,
        "serial_sha256": mkapp::cpio::sha256_hex(&serial_bytes),
        "accel_requested": accel_name,
        "accel": accel.as_arg(),
        "accel_attempts": meta["accel_attempts"].clone(),
        "accel_fallback": meta["accel_fallback"].clone(),
        "accel_fallback_reason": meta["accel_fallback_reason"].clone(),
        "accel_wall_seconds": meta["accel_wall_seconds"].clone(),
        "ready": READY_MARKER,
        "armed": if reload_debug { Value::String(RELOAD_ARMED_MARKER.to_string()) } else { Value::Null },
        "qemu_pid": child.id(),
    });
    if json_mode {
        println!("{receipt}");
    } else {
        println!(
            "run-desktop: PASS run={} accel={} serial.sock={}",
            run.path().display(),
            accel.as_arg(),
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
        "reload_binding": {
            "schema": APP_RELOAD_BINDING_SCHEMA,
            "guest_path": APP_RELOAD_GUEST_PATH,
            "fixture_path": APP_RELOAD_FIXTURE_NAME,
            "initrd_path": APP_RELOAD_INITRD_NAME,
            "transport": APP_RELOAD_TRANSPORT,
            "adapter": "arm64-bsh-rootfs-cpio",
            "proof": "NOT_RUN (image producer self-test only)",
        },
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
    fn reject_extra_or_production_sources_before_io() {
        let path = PathBuf::from("nonexistent.bui");
        assert_eq!(prepare_sources(false, &[path.clone()]).unwrap_err().code, 2);
        assert_eq!(prepare_sources(true, &[path.clone(), path.clone(), path]).unwrap_err().code, 2);
        assert!(prepare_sources(false, &[]).unwrap().is_empty());
    }

    #[test]
    fn only_distinct_bounded_bui_sources_are_frozen() {
        let dir = std::env::temp_dir().join(format!("berry-run-slots-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let files = [dir.join("a.bui"), dir.join("b.bui")];
        let a = crate::dev_loop::golden_bui(b"first");
        let b = crate::dev_loop::golden_bui(b"second");
        fs::write(&files[0], &a).unwrap();
        fs::write(&files[1], &a).unwrap();
        assert!(prepare_sources(true, &files).unwrap_err().to_string().contains("identical"));
        fs::write(&files[1], &b).unwrap();
        let frozen = prepare_sources(true, &files).unwrap();
        fs::write(&files[1], b"not BUI1").unwrap();
        assert!(prepare_sources(true, &files).is_err());
        fs::write(&files[1], vec![0u8; berry_guiproto::app_reload::APP_RELOAD_PAYLOAD_MAX + 1]).unwrap();
        assert!(prepare_sources(true, &files).unwrap_err().to_string().contains("exceeds"));
        stage_sources(&dir, &frozen).unwrap();
        assert_eq!(fs::read(dir.join(RELOAD_SLOTS[0].fixture)).unwrap(), a);
        assert_eq!(fs::read(dir.join(RELOAD_SLOTS[1].fixture)).unwrap(), b);
        fs::remove_dir_all(dir).unwrap();
    }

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

    #[test]
    fn only_host_side_failures_retry_tcg() {
        let error = || BerryError::device("x");
        assert!(NotReady::Backend(error()).retryable());
        assert!(NotReady::Window(error()).retryable());
        assert!(!NotReady::Guest(error()).retryable(), "a guest verdict is final");
        assert_eq!(NotReady::Guest(BerryError::timeout("t")).into_error().code, 4);
        assert!(GUEST_PANIC_MARKERS.contains(&"KERNEL PANIC"));
    }
}
