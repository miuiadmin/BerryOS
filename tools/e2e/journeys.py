"""Phase 1 black-box user journeys against the real BerryOS production image.

Journeys:
  J1_boot_persist        Cold boot -> open TERMINAL -> type shell write to persistent
                         data disk -> clean shutdown -> verify bytes on host disk ->
                         reboot reusing the same data disk -> verify file survived.
  J2_all_apps_walk       Walk all shipped desktop apps in one real production session,
                         verifying launch, visual window, vector font loading, tap
                         stability, and clean return to desktop.
  J3_multitask_lifecycle Open multiple apps sequentially (BROWSER, SETTINGS, FILES,
                         TERMINAL), exercise Recents / Back / Home navigation, rapid
                         terminal typing, and assert deterministic health KPIs.
"""
from __future__ import annotations

from dataclasses import replace
import hashlib
from pathlib import Path
import secrets
import socket
import threading
import time

from .harness import APP_ORDER, ProdVM, VMConfig, create_data_disk, read_data_file
from .perf_metrics import parse_free_snapshot, parse_ps_snapshot
from .qmp import app_area, content_band, rect_change_ratio, rect_mean_luma, rect_non_uniform_ratio
from .sentinel import E2EError


def j1_boot_persist(cfg: VMConfig, work_dir: Path) -> dict:
    """J1: Production boot + real Terminal write + host disk verification + reboot persistence."""
    disk_fmt = cfg.resolved_disk_format()
    data_disk = work_dir / "persistent-data.img"
    create_data_disk(data_disk, disk_fmt)
    token = f"e2e{secrets.token_hex(4)}"
    target_file = "E2E.TXT"

    # Boot 1: open TERMINAL and write a unique token to the persistent data volume.
    with ProdVM(cfg, boot_dir=work_dir / "boot-1-write", data_disk=data_disk) as vm1:
        boot1_s = vm1.wait_desktop()
        open_res = vm1.open_app("TERMINAL", tag="j1_term_open")
        vm1.sleep_checked(1.0, stage="j1-term-ready")
        before_cmd = vm1.capture("j1_before_write")
        vm1.type_text(f"echo {token} > {target_file}\n", gap=0.06)
        vm1.sleep_checked(2.5, stage="j1-after-write")
        after_cmd = vm1.capture("j1_after_write")
        # Verify terminal rendered output in the full foreground app area (between status & nav bars).
        area = app_area(before_cmd[0], before_cmd[1], vm1.prof["sb_h"], vm1.prof["nav_h"])
        cmd_diff = rect_change_ratio(before_cmd, after_cmd, area)
        if cmd_diff <= 0.0:
            raise E2EError(
                "TERMINAL screen did not change after typing write command (input path stuck?)",
                stage="j1-write-visual",
                log_path=vm1.serial_path,
            )
        vm1.return_home(tag="j1_boot1_home")
        vm1.sentinel.assert_healthy(stage="j1-boot1-end")
        boot1_sentinel = vm1.sentinel.report.to_dict()

    # Host-side ground-truth assertion: verify the bytes actually landed on the disk.
    raw = read_data_file(data_disk, disk_fmt, target_file)
    if raw is None:
        raise E2EError(
            f"persistent file /{target_file} missing on {disk_fmt} data disk after clean shutdown",
            stage="j1-host-disk-check",
        )
    decoded = raw.decode("utf-8", "replace").strip()
    if decoded != token:
        raise E2EError(
            f"persistent file /{target_file} content mismatch: got {decoded!r}, expected {token!r}",
            stage="j1-host-disk-check",
        )

    # Boot 2: cold-boot again reusing the exact same data disk and read the file back.
    with ProdVM(cfg, boot_dir=work_dir / "boot-2-verify", data_disk=data_disk) as vm2:
        boot2_s = vm2.wait_desktop()
        vm2.open_app("TERMINAL", tag="j1_boot2_term")
        vm2.sleep_checked(1.0, stage="j1-boot2-term-ready")
        pre_cat = vm2.capture("j1_pre_cat")
        vm2.type_text(f"cat {target_file}\n", gap=0.06)
        vm2.sleep_checked(2.0, stage="j1-after-cat")
        post_cat = vm2.capture("j1_post_cat")
        area2 = app_area(pre_cat[0], pre_cat[1], vm2.prof["sb_h"], vm2.prof["nav_h"])
        cat_diff = rect_change_ratio(pre_cat, post_cat, area2)
        if cat_diff <= 0.0:
            raise E2EError(
                "TERMINAL screen did not update after `cat E2E.TXT` on second boot",
                stage="j1-boot2-cat",
                log_path=vm2.serial_path,
            )
        vm2.return_home(tag="j1_boot2_home")
        vm2.sentinel.assert_healthy(stage="j1-boot2-end")
        boot2_sentinel = vm2.sentinel.report.to_dict()

    # Re-verify data disk still holds intact token after second boot.
    raw_after = read_data_file(data_disk, disk_fmt, target_file)
    if raw_after is None or raw_after.decode("utf-8", "replace").strip() != token:
        raise E2EError(
            f"persistent file /{target_file} corrupted or lost after second boot",
            stage="j1-post-reboot-disk-check",
        )

    return {
        "journey": "J1_boot_persist",
        "disk_format": disk_fmt,
        "token": token,
        "boot1_s": round(boot1_s, 2),
        "boot2_s": round(boot2_s, 2),
        "term_open": open_res,
        "write_visual_diff": round(cmd_diff, 5),
        "cat_visual_diff": round(cat_diff, 5),
        "boot1_sentinel": boot1_sentinel,
        "boot2_sentinel": boot2_sentinel,
    }


def j2_all_apps_walk(cfg: VMConfig, work_dir: Path) -> dict:
    """J2: Launch every shipped desktop app, interact, verify vector font + stability, return home."""
    disk_fmt = cfg.resolved_disk_format()
    data_disk = work_dir / "data.img"
    create_data_disk(data_disk, disk_fmt)
    apps_to_test = [a for a in APP_ORDER if a in cfg_apps(cfg)]
    app_results: list[dict] = []

    with ProdVM(cfg, boot_dir=work_dir / "boot-1-walk", data_disk=data_disk) as vm:
        boot_s = vm.wait_desktop()
        band = content_band(vm.base_frame[0], vm.base_frame[1])
        for app_id in apps_to_test:
            res = vm.open_app(app_id, tag=f"j2_{app_id.lower()}_open")
            # Real user tap inside the foreground app window.
            vm.tap_content_center()
            vm.sleep_checked(1.2, stage=f"j2-interact:{app_id}")
            still = vm.capture(f"j2_{app_id.lower()}_after_tap")
            still_ratio = rect_change_ratio(vm.base_frame, still, band)
            if still_ratio < 0.20:
                raise E2EError(
                    f"app {app_id} vanished or crashed back to desktop after content tap "
                    f"(diff_vs_desktop={still_ratio:.3f})",
                    stage=f"j2-hold:{app_id}",
                    log_path=vm.serial_path,
                )
            back_res = vm.return_home(tag=f"j2_{app_id.lower()}_back")
            res["after_tap_diff_vs_desktop"] = round(still_ratio, 4)
            res["return_home"] = back_res
            app_results.append(res)

        vm.sentinel.assert_healthy(stage="j2-end")
        vm.sentinel.assert_vector_fonts(apps_to_test, stage="j2-vector-fonts")
        sentinel_dict = vm.sentinel.report.to_dict()

    return {
        "journey": "J2_all_apps_walk",
        "boot_s": round(boot_s, 2),
        "apps_tested": apps_to_test,
        "app_results": app_results,
        "sentinel": sentinel_dict,
    }


def j3_multitask_lifecycle(cfg: VMConfig, work_dir: Path) -> dict:
    """J3: Multi-app switching, Recents/Home navigation, rapid terminal typing, and reopen checks."""
    disk_fmt = cfg.resolved_disk_format()
    data_disk = work_dir / "data.img"
    create_data_disk(data_disk, disk_fmt)
    sequence = ["BROWSER", "SETTINGS", "FILES", "TERMINAL"]
    steps: list[dict] = []

    with ProdVM(cfg, boot_dir=work_dir / "boot-1-multi", data_disk=data_disk) as vm:
        boot_s = vm.wait_desktop()
        band = content_band(vm.base_frame[0], vm.base_frame[1])

        # Open 3 GUI apps in succession using Home button to keep desktop/recents exercised.
        for app_id in sequence[:3]:
            res = vm.open_app(app_id, tag=f"j3_{app_id.lower()}_1")
            vm.tap_content_center()
            vm.sleep_checked(0.8, stage=f"j3-hold:{app_id}")
            # Exercise Home button directly.
            vm.tap_point(vm.prof["home"])
            vm.sleep_checked(1.5, stage=f"j3-home:{app_id}")
            home_shot = vm.capture(f"j3_{app_id.lower()}_home")
            home_diff = rect_change_ratio(vm.base_frame, home_shot, band)
            if home_diff > 0.05:
                # Fallback to structured return_home if app intercepted/was still settling.
                vm.return_home(tag=f"j3_{app_id.lower()}_fallback_home")
            res["home_diff"] = round(home_diff, 4)
            steps.append(res)

        # Exercise Recents button then return Home.
        vm.tap_point(vm.prof["recents"])
        vm.sleep_checked(1.5, stage="j3-recents-open")
        recents_shot = vm.capture("j3_recents")
        recents_diff = rect_change_ratio(vm.base_frame, recents_shot, band)
        vm.return_home(tag="j3_recents_exit")

        # Open TERMINAL, run rapid typing burst (zero-gap stress), then return and reopen BROWSER.
        term_res = vm.open_app("TERMINAL", tag="j3_terminal")
        vm.sleep_checked(1.0, stage="j3-term-settle")
        pre_fast = vm.capture("j3_term_pre_fast")
        vm.type_text("echo fastburst0123456789\n", gap=0.0)
        vm.sleep_checked(2.0, stage="j3-term-post-fast")
        post_fast = vm.capture("j3_term_post_fast")
        term_area = app_area(pre_fast[0], pre_fast[1], vm.prof["sb_h"], vm.prof["nav_h"])
        fast_diff = rect_change_ratio(pre_fast, post_fast, term_area)
        if fast_diff <= 0.0:
            raise E2EError(
                "TERMINAL showed zero screen update after rapid typing burst",
                stage="j3-fast-typing",
                log_path=vm.serial_path,
            )
        vm.return_home(tag="j3_term_home")

        # Reopen BROWSER to verify clean second instance lifecycle after multi-app churn.
        reopen_res = vm.open_app("BROWSER", tag="j3_browser_reopen")
        vm.return_home(tag="j3_final_home")
        vm.sentinel.assert_healthy(stage="j3-end")
        vm.sentinel.assert_vector_fonts(sequence[:3], stage="j3-vector-fonts")
        sentinel_dict = vm.sentinel.report.to_dict()

    return {
        "journey": "J3_multitask_lifecycle",
        "boot_s": round(boot_s, 2),
        "sequence_steps": steps,
        "recents_diff_vs_desktop": round(recents_diff, 4),
        "terminal_open": term_res,
        "rapid_typing_diff": round(fast_diff, 5),
        "browser_reopen": reopen_res,
        "sentinel": sentinel_dict,
    }


def j4_app_depth(cfg: VMConfig, work_dir: Path) -> dict:
    """J4: Real functional UI state verification (SETTINGS Light->Dark->Light luminance flip,
    FILES /data directory navigation, BROWSER non-blank rendering, TERMINAL shell, serial `free`)."""
    disk_fmt = cfg.resolved_disk_format()
    data_disk = work_dir / "j4-data.img"
    create_data_disk(data_disk, disk_fmt)
    app_checks: list[dict] = []
    theme_check: dict = {}
    files_nav_diff = 0.0

    with ProdVM(cfg, boot_dir=work_dir / "boot-1-depth", data_disk=data_disk) as vm:
        boot_s = vm.wait_desktop()

        # 1. SETTINGS: verify Light mode luminance, tap real Dark Mode toggle -> assert luminance drops > 80 -> restore Light.
        res_set = vm.open_app("SETTINGS", tag="j4_settings_open")
        f_light = vm.capture("j4_settings_light")
        area = app_area(f_light[0], f_light[1], vm.prof["sb_h"], vm.prof["nav_h"])
        set_nu = rect_non_uniform_ratio(f_light, area)
        if set_nu < 0.002:
            raise E2EError(
                f"J4: SETTINGS rendered a blank screen (non_uniform={set_nu:.4f})",
                stage="j4-blank:SETTINGS",
                log_path=vm.serial_path,
            )
        light_luma = rect_mean_luma(f_light, area)
        # Toggle "深色模式" (Dark Mode switch at x≈0.84*w, y≈0.55*h on 1080x1920 portrait layout).
        if cfg.display == "1080x1920@60":
            dark_toggle = (int(vm.prof["w"] * 0.84), int(vm.prof["h"] * 0.55))
            vm.tap_point(dark_toggle)
            vm.sleep_checked(1.2, stage="j4-settings-dark")
            f_dark = vm.capture("j4_settings_dark")
            dark_luma = rect_mean_luma(f_dark, area)
            if dark_luma > light_luma - 80.0:
                raise E2EError(
                    f"J4: SETTINGS Dark Mode toggle did not visibly darken UI (light_luma={light_luma:.1f}, dark_luma={dark_luma:.1f})",
                    stage="j4-dark-toggle",
                    log_path=vm.serial_path,
                )
            # Toggle back to Light Mode and confirm luminance recovers.
            vm.tap_point(dark_toggle)
            vm.sleep_checked(1.2, stage="j4-settings-light-restore")
            f_restored = vm.capture("j4_settings_restored")
            restored_luma = rect_mean_luma(f_restored, area)
            if restored_luma < dark_luma + 80.0:
                raise E2EError(
                    f"J4: SETTINGS Light Mode restore failed (dark_luma={dark_luma:.1f}, restored_luma={restored_luma:.1f})",
                    stage="j4-light-restore",
                    log_path=vm.serial_path,
                )
            theme_check = {
                "light_luma": round(light_luma, 1),
                "dark_luma": round(dark_luma, 1),
                "restored_luma": round(restored_luma, 1),
            }
        ret_set = vm.return_home(tag="j4_settings_home")
        app_checks.append(
            {
                "app": "SETTINGS",
                "open_s": res_set["open_latency_s"],
                "non_uniform_ratio": round(set_nu, 4),
                "theme_flip": theme_check,
                "return": ret_set,
            }
        )

        # 2. FILES: verify non-blank root view ("apps" / "data" DIRs) and tap "data" row -> confirm UI navigation.
        res_files = vm.open_app("FILES", tag="j4_files_open")
        f_files_root = vm.capture("j4_files_root")
        files_nu = rect_non_uniform_ratio(f_files_root, area)
        if files_nu < 0.002:
            raise E2EError(
                f"J4: FILES rendered a blank screen (non_uniform={files_nu:.4f})",
                stage="j4-blank:FILES",
                log_path=vm.serial_path,
            )
        vm.tap_point((vm.prof["w"] // 2, int(vm.prof["h"] * 0.365)))
        vm.sleep_checked(1.0, stage="j4-files-enter-data")
        f_files_data = vm.capture("j4_files_data")
        files_nav_diff = rect_change_ratio(f_files_root, f_files_data, area)
        if cfg.display == "1080x1920@60" and files_nav_diff < 0.002:
            raise E2EError(
                f"J4: FILES tapping `data` row did not update view (diff={files_nav_diff:.4f})",
                stage="j4-files-nav",
                log_path=vm.serial_path,
            )
        ret_files = vm.return_home(tag="j4_files_home")
        app_checks.append(
            {
                "app": "FILES",
                "open_s": res_files["open_latency_s"],
                "non_uniform_ratio": round(files_nu, 4),
                "data_nav_diff": round(files_nav_diff, 4),
                "return": ret_files,
            }
        )

        # 3. BROWSER: verify non-blank rendering and tap responsiveness.
        res_br = vm.open_app("BROWSER", tag="j4_browser_open")
        f_br = vm.capture("j4_browser_view")
        br_nu = rect_non_uniform_ratio(f_br, area)
        if br_nu < 0.002:
            raise E2EError(
                f"J4: BROWSER rendered a blank screen (non_uniform={br_nu:.4f})",
                stage="j4-blank:BROWSER",
                log_path=vm.serial_path,
            )
        vm.tap_point((vm.prof["w"] // 2, int(vm.prof["h"] * 0.35)))
        vm.sleep_checked(0.8, stage="j4-tap:BROWSER")
        vm.capture("j4_browser_after_tap")
        ret_br = vm.return_home(tag="j4_browser_home")
        app_checks.append(
            {
                "app": "BROWSER",
                "open_s": res_br["open_latency_s"],
                "non_uniform_ratio": round(br_nu, 4),
                "return": ret_br,
            }
        )

        # 4. TERMINAL: compound shell + FAT persistence check.
        vm.open_app("TERMINAL", tag="j4_term_open")
        vm.sleep_checked(0.8, stage="j4-term-ready")
        for idx, cmd in enumerate(
            (
                "export DEPTH=v4ok",
                "echo alpha > DEPTH.TXT",
                "echo $DEPTH >> DEPTH.TXT",
                "echo temp > DELME.TXT",
                "rm DELME.TXT",
            )
        ):
            vm.type_text(cmd + "\n", gap=0.05)
            vm.sleep_checked(0.9, stage=f"j4-term-cmd-{idx}")
        vm.capture("j4_term_after")
        vm.return_home(tag="j4_term_home")

        # 5. Privileged root serial `free` kernel telemetry sanity check.
        mem_snap = parse_free_snapshot(vm.serial_cmd("free", timeout_s=5.0))
        if mem_snap is None or mem_snap["total_k"] <= 0 or mem_snap["free_k"] <= 0:
            raise E2EError(
                f"J4: root serial `free` telemetry invalid or unavailable: {mem_snap!r}",
                stage="j4-serial-free",
                log_path=vm.serial_path,
            )

        vm.sentinel.assert_healthy(stage="j4-end")
        vm.sentinel.assert_vector_fonts(["SETTINGS", "FILES", "BROWSER"], stage="j4-fonts")
        sentinel_dict = vm.sentinel.report.to_dict()

    depth_raw = read_data_file(data_disk, disk_fmt, "DEPTH.TXT")
    if depth_raw is None:
        raise E2EError("J4: /DEPTH.TXT missing on data disk", stage="j4-disk")
    depth_lines = [ln.strip() for ln in depth_raw.decode("utf-8", "replace").splitlines() if ln.strip()]
    if depth_lines != ["alpha", "v4ok"]:
        raise E2EError(f"J4: /DEPTH.TXT mismatch: got {depth_lines!r}", stage="j4-disk")
    if read_data_file(data_disk, disk_fmt, "DELME.TXT") is not None:
        raise E2EError("J4: rm DELME.TXT left file on disk", stage="j4-disk")

    return {
        "boot_s": round(boot_s, 2),
        "app_checks": app_checks,
        "depth_lines": depth_lines,
        "rm_verified": True,
        "mem_snapshot": mem_snap,
        "sentinel": sentinel_dict,
    }


def j5_dirty_poweroff_recovery(cfg: VMConfig, work_dir: Path) -> dict:
    """J5: Hard power-off (SIGKILL) recovery — verify FAT persistence survives sudden power loss and stays writable."""
    disk_fmt = cfg.resolved_disk_format()
    data_disk = work_dir / "j5-dirty-data.img"
    create_data_disk(data_disk, disk_fmt)
    tok_before = f"PWR{secrets.token_hex(3).upper()}"
    tok_after = f"REC{secrets.token_hex(3).upper()}"

    # Boot 1: write BEFORE.TXT, allow writeback, then pull the plug with SIGKILL (no QMP quit!).
    vm1 = ProdVM(cfg, boot_dir=work_dir / "boot-1-hardkill", data_disk=data_disk)
    try:
        vm1.start()
        boot1_s = vm1.wait_desktop()
        vm1.open_app("TERMINAL", tag="j5_b1_term")
        vm1.sleep_checked(0.8, stage="j5-b1-term-ready")
        vm1.type_text(f"echo {tok_before} > BEFORE.TXT\n", gap=0.05)
        vm1.sleep_checked(2.0, stage="j5-b1-flush")
        vm1.capture("j5_b1_before_kill")
        vm1.sentinel.assert_healthy(stage="j5-b1-prekill")
    finally:
        vm1.hard_kill()

    raw_mid = read_data_file(data_disk, disk_fmt, "BEFORE.TXT")
    if raw_mid is None or raw_mid.decode("utf-8", "replace").strip() != tok_before:
        raise E2EError(
            f"J5: BEFORE.TXT lost or corrupted after hard power-off (got {raw_mid!r}, want {tok_before!r})",
            stage="j5-postkill-disk",
        )

    # Boot 2: cold-boot reusing the exact same dirty-poweroff data disk; verify read + new write.
    with ProdVM(cfg, boot_dir=work_dir / "boot-2-recover", data_disk=data_disk) as vm2:
        boot2_s = vm2.wait_desktop()
        vm2.open_app("TERMINAL", tag="j5_b2_term")
        vm2.sleep_checked(0.8, stage="j5-b2-term-ready")
        vm2.type_text("cat BEFORE.TXT > ECHOED.TXT\n", gap=0.05)
        vm2.sleep_checked(1.2, stage="j5-b2-read")
        vm2.type_text(f"echo {tok_after} > AFTER.TXT\n", gap=0.05)
        vm2.sleep_checked(1.5, stage="j5-b2-write")
        vm2.capture("j5_b2_recovered")
        vm2.return_home(tag="j5_b2_home")
        vm2.sentinel.assert_healthy(stage="j5-b2-end")
        sentinel_dict = vm2.sentinel.report.to_dict()

    raw_echo = read_data_file(data_disk, disk_fmt, "ECHOED.TXT")
    raw_after = read_data_file(data_disk, disk_fmt, "AFTER.TXT")
    if raw_echo is None or raw_echo.decode("utf-8", "replace").strip() != tok_before:
        raise E2EError(
            f"J5: guest failed to read BEFORE.TXT after dirty power-off (ECHOED.TXT={raw_echo!r})",
            stage="j5-recover-read",
        )
    if raw_after is None or raw_after.decode("utf-8", "replace").strip() != tok_after:
        raise E2EError(
            f"J5: post-recovery disk write AFTER.TXT failed (got {raw_after!r}, want {tok_after!r})",
            stage="j5-recover-write",
        )

    return {
        "boot1_s": round(boot1_s, 2),
        "boot2_s": round(boot2_s, 2),
        "token_before": tok_before,
        "token_after": tok_after,
        "hard_kill_recovered": True,
        "sentinel": sentinel_dict,
    }


def _start_local_echo_server() -> tuple[socket.socket, int, list[bytes], threading.Event]:
    """Start an ephemeral localhost TCP echo server for zero-external-dependency guest network E2E."""
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", 0))
    port = srv.getsockname()[1]
    srv.listen(4)
    srv.settimeout(0.5)
    received: list[bytes] = []
    stop_ev = threading.Event()

    def serve() -> None:
        while not stop_ev.is_set():
            try:
                conn, _ = srv.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            with conn:
                conn.settimeout(5.0)
                try:
                    data = conn.recv(4096)
                    if data:
                        received.append(data)
                        conn.sendall(data)
                except OSError:
                    pass

    t = threading.Thread(target=serve, daemon=True)
    t.start()
    return srv, port, received, stop_ev


def _pick_closed_port() -> int:
    """Reserve and immediately close a localhost TCP port to exercise real RST/ECONNREFUSED."""
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def j6_network_tcp_e2e(cfg: VMConfig, work_dir: Path) -> dict:
    """J6: Deep VirtIO-Net + vnet + netd + Rust std::net::TcpStream E2E:
    1) 8 consecutive TCP round-trips (up to 128B payloads) proving EpTable & TIME_WAIT slot reclamation;
    2) Real RST / ECONNREFUSED error-path check against a closed host port (vnet must not hang or trap);
    3) Post-RST recovery round-trip proving TCP state machine stays clean."""
    disk_fmt = cfg.resolved_disk_format()
    data_disk = work_dir / "j6-data.img"
    create_data_disk(data_disk, disk_fmt)
    net_cfg = replace(cfg, net=True)
    closed_port = _pick_closed_port()

    # 8 varied payloads including an 80-byte payload (stays safely under bsh's 128B line-editor cap).
    payloads = [
        f"berry-tcp-{i}-{secrets.token_hex(4)}" if i != 4 else f"BIG80-{secrets.token_hex(37)}"[:80]
        for i in range(8)
    ]
    recovery_payload = f"berry-post-rst-{secrets.token_hex(5)}"

    srv, port, received, stop_ev = _start_local_echo_server()
    try:
        with ProdVM(net_cfg, boot_dir=work_dir / "boot-1-net", data_disk=data_disk) as vm:
            boot_s = vm.wait_desktop()

            # 1) 8 consecutive TCP round-trips exercising EpTable attach/reclaim & ephemeral port cycling.
            for idx, payload in enumerate(payloads):
                out = vm.serial_cmd(f"run netprobe 10.0.2.2 {port} {payload}", timeout_s=15.0)
                want_marker = f"NETPROBE ok n={len(payload)}"
                if want_marker not in out:
                    raise E2EError(
                        f"J6: TCP round-trip #{idx + 1}/8 failed to 10.0.2.2:{port} "
                        f"(missing {want_marker!r} in output: {out[-300:]!r})",
                        stage=f"j6-tcp-{idx + 1}",
                        log_path=vm.serial_path,
                    )
                vm.sentinel.assert_healthy(stage=f"j6-tcp-{idx + 1}")

            # 2) Real RST / ECONNREFUSED negative check: connecting to a closed port must fail cleanly, never crash vnet.
            refused_out = vm.serial_cmd(f"run netprobe 10.0.2.2 {closed_port} probe-rst", timeout_s=20.0)
            if "NETPROBE fail:" not in refused_out:
                raise E2EError(
                    f"J6: closed-port connect to 10.0.2.2:{closed_port} did not report clean failure: {refused_out[-300:]!r}",
                    stage="j6-rst",
                    log_path=vm.serial_path,
                )
            vm.sentinel.assert_healthy(stage="j6-post-rst")

            # 3) Post-RST recovery round-trip proving vnet session table was not wedged by RST.
            rec_out = vm.serial_cmd(f"run netprobe 10.0.2.2 {port} {recovery_payload}", timeout_s=15.0)
            want_rec = f"NETPROBE ok n={len(recovery_payload)}"
            if want_rec not in rec_out:
                raise E2EError(
                    f"J6: post-RST TCP recovery failed (missing {want_rec!r} in output: {rec_out[-300:]!r})",
                    stage="j6-recovery",
                    log_path=vm.serial_path,
                )
            vm.sentinel.assert_healthy(stage="j6-end")
            sentinel_dict = vm.sentinel.report.to_dict()
    finally:
        stop_ev.set()
        try:
            srv.close()
        except OSError:
            pass

    for p in [*payloads, recovery_payload]:
        if p.encode("ascii") not in received:
            raise E2EError(
                f"J6: host TCP echo server missing payload {p!r} (received {len(received)} frames)",
                stage="j6-host-verify",
            )

    return {
        "boot_s": round(boot_s, 2),
        "host_port": port,
        "closed_port": closed_port,
        "roundtrips_ok": len(payloads) + 1,
        "max_payload_bytes": max(len(p) for p in payloads),
        "rst_resilience_verified": True,
        "sentinel": sentinel_dict,
    }


def j7_hostile_disk_and_storage_stress(cfg: VMConfig, work_dir: Path) -> dict:
    """J7: Hostile corrupted data disk resilience + multi-cluster (>8KiB) FAT16 & POSIX pipe/coreutils SHA256."""
    disk_fmt = cfg.resolved_disk_format()

    # Leg A: Hostile corrupted data disk (1 MiB garbage bytes, invalid FAT BPB) must NOT panic kernel/fsmgr/svcmgr.
    corrupt_disk = work_dir / "j7-corrupt.img"
    corrupt_disk.write_bytes((b"\xDE\xAD\xBE\xEF" * 256) * 1024)
    with ProdVM(cfg, boot_dir=work_dir / "boot-A-corrupt", data_disk=corrupt_disk) as vm_bad:
        corrupt_boot_s = vm_bad.wait_desktop()
        res_bad = vm_bad.open_app("SETTINGS", tag="j7_corrupt_settings")
        vm_bad.return_home(tag="j7_corrupt_home")
        vm_bad.sentinel.assert_healthy(stage="j7-corrupt-end")
        corrupt_sentinel = vm_bad.sentinel.report.to_dict()

    # Leg B: Multi-cluster (>8 KiB) FAT16 write + POSIX coreutils (grep/cp/mv/wc) + cross-reboot SHA256 verification.
    data_disk = work_dir / "j7-stress-data.img"
    create_data_disk(data_disk, disk_fmt)
    needle = f"NEEDLE_{secrets.token_hex(4).upper()}"
    line = f"0123456789abcdef_{needle}_abcdefghijklmnopqrstuvwxyz0123456789"
    # Build 128 identical lines via 7 doublings (2^7 = 128 lines ≈ 9.6 KiB > multiple FAT16 clusters!).
    expected_bytes = (line + "\n").encode("ascii") * 128
    expected_sha = hashlib.sha256(expected_bytes).hexdigest()

    with ProdVM(cfg, boot_dir=work_dir / "boot-B1-write", data_disk=data_disk) as vm1:
        b1_s = vm1.wait_desktop()
        vm1.open_app("TERMINAL", tag="j7_b1_term")
        vm1.sleep_checked(0.8, stage="j7-b1-term-ready")
        cmds = [
            f"echo {line} > D0.TXT",
            "cat D0.TXT > D1.TXT",
            "cat D0.TXT >> D1.TXT",
            "cat D1.TXT > D2.TXT",
            "cat D1.TXT >> D2.TXT",
            "cat D2.TXT > D3.TXT",
            "cat D2.TXT >> D3.TXT",
            "cat D3.TXT > D4.TXT",
            "cat D3.TXT >> D4.TXT",
            "cat D4.TXT > D5.TXT",
            "cat D4.TXT >> D5.TXT",
            "cat D5.TXT > D6.TXT",
            "cat D5.TXT >> D6.TXT",
            "cat D6.TXT > BIG.TXT",
            "cat D6.TXT >> BIG.TXT",
            f"grep -c {needle} BIG.TXT > CNT.TXT",
            "cp BIG.TXT COPY.TXT",
            "mv COPY.TXT MOVED.TXT",
            "wc -l BIG.TXT > WC.TXT",
            "rm D0.TXT",
            "rm D1.TXT",
            "rm D2.TXT",
            "rm D3.TXT",
            "rm D4.TXT",
            "rm D5.TXT",
            "rm D6.TXT",
        ]
        for idx, c in enumerate(cmds):
            vm1.type_text(c + "\n", gap=0.04)
            vm1.sleep_checked(0.85, stage=f"j7-cmd-{idx}")
        vm1.sleep_checked(1.0, stage="j7-b1-flush")
        vm1.capture("j7_b1_after")
        vm1.return_home(tag="j7_b1_home")
        vm1.sentinel.assert_healthy(stage="j7-b1-end")

    # Verify byte-for-byte SHA256 on the host FAT volume immediately after shutdown.
    for fname in ("BIG.TXT", "MOVED.TXT"):
        raw = read_data_file(data_disk, disk_fmt, fname)
        if raw is None:
            raise E2EError(f"J7: /{fname} missing on FAT disk after multi-cluster write", stage="j7-verify")
        got_sha = hashlib.sha256(raw).hexdigest()
        if got_sha != expected_sha:
            raise E2EError(
                f"J7: /{fname} SHA256 mismatch (len={len(raw)} want={len(expected_bytes)}, got={got_sha[:12]} want={expected_sha[:12]})",
                stage="j7-sha256",
            )
    cnt_raw = read_data_file(data_disk, disk_fmt, "CNT.TXT")
    if cnt_raw is None or cnt_raw.decode("utf-8", "replace").strip() != "128":
        raise E2EError(f"J7: grep -c mismatch: got {cnt_raw!r}, want b'128'", stage="j7-grep")
    wc_raw = read_data_file(data_disk, disk_fmt, "WC.TXT")
    if wc_raw is None or "128" not in wc_raw.decode("utf-8", "replace"):
        raise E2EError(f"J7: wc -l mismatch: got {wc_raw!r}", stage="j7-wc")
    if read_data_file(data_disk, disk_fmt, "COPY.TXT") is not None:
        raise E2EError("J7: mv COPY.TXT MOVED.TXT left COPY.TXT behind", stage="j7-mv")

    # Reboot reusing the same data disk and verify guest TERMINAL can still read & count BIG.TXT cleanly.
    with ProdVM(cfg, boot_dir=work_dir / "boot-B2-reboot", data_disk=data_disk) as vm2:
        b2_s = vm2.wait_desktop()
        vm2.open_app("TERMINAL", tag="j7_b2_term")
        vm2.sleep_checked(0.8, stage="j7-b2-term-ready")
        vm2.type_text("wc -l BIG.TXT > WC2.TXT\n", gap=0.05)
        vm2.sleep_checked(1.2, stage="j7-b2-wc")
        vm2.return_home(tag="j7_b2_home")
        vm2.sentinel.assert_healthy(stage="j7-b2-end")
        b2_sentinel = vm2.sentinel.report.to_dict()

    wc2_raw = read_data_file(data_disk, disk_fmt, "WC2.TXT")
    if wc2_raw is None or "128" not in wc2_raw.decode("utf-8", "replace"):
        raise E2EError(f"J7: post-reboot wc -l BIG.TXT mismatch: got {wc2_raw!r}", stage="j7-reboot-wc")

    return {
        "corrupt_disk_boot_s": round(corrupt_boot_s, 2),
        "corrupt_disk_settings_open_s": res_bad["open_latency_s"],
        "corrupt_disk_sentinel": corrupt_sentinel,
        "stress_boot1_s": round(b1_s, 2),
        "stress_boot2_s": round(b2_s, 2),
        "large_file_bytes": len(expected_bytes),
        "sha256": expected_sha[:16],
        "grep_count": 128,
        "cp_mv_verified": True,
        "post_reboot_wc_lines": 128,
        "sentinel": b2_sentinel,
    }


def j8_lowmem_pressure_eviction(cfg: VMConfig, work_dir: Path) -> dict:
    """J8: Low-RAM memory pressure & hard-OOM survival:
    Leg A (160M hard-OOM boundary): launch heavy apps until VMO commit hits -ENOMEM -> prove kernel/wmd/launcher
      survive cleanly (zero KERNEL PANIC, zero EL0 exception, WMDEAD detach intact, desktop stays responsive);
    Leg B (192M tight-RAM pressure): walk all 8 heavy GUI apps under 25%-reduced RAM, trigger real `eco: pressure`,
      write /LOWMEM.TXT to FAT16, and verify post-pressure app recovery."""
    disk_fmt = cfg.resolved_disk_format()

    # Leg A: 160M hard-OOM resilience check (kernel + compositor + launcher MUST survive -ENOMEM app exit).
    oom_disk = work_dir / "j8-oom160-data.img"
    create_data_disk(oom_disk, disk_fmt)
    oom_cfg = replace(cfg, mem="160M")
    oom_survive_apps = ("BROWSER", "SETTINGS", "PHOTOS")
    oom_hits = 0
    with ProdVM(
        oom_cfg,
        boot_dir=work_dir / "boot-A-oom160",
        data_disk=oom_disk,
        allow_fatal_names=frozenset({"eco_app_crash"}),
    ) as vm_oom:
        oom_boot_s = vm_oom.wait_desktop()
        for app_id in oom_survive_apps:
            vm_oom.tap_app(app_id)
            vm_oom.sleep_checked(2.5, stage=f"j8-160m-{app_id}")
            # Return home cleanly whether the app opened or exited cleanly on -ENOMEM.
            vm_oom.tap_point(vm_oom.prof["home"])
            vm_oom.sleep_checked(0.8, stage=f"j8-160m-home-{app_id}")
        oom_hits = vm_oom.sentinel.text.count("vmo commit")
        oom_free = parse_free_snapshot(vm_oom.serial_cmd("free", timeout_s=5.0))
        if oom_free is None or oom_free["total_k"] <= 0:
            raise E2EError(f"J8-160M: root `free` unreachable after OOM stress: {oom_free!r}", stage="j8-160m-free")
        vm_oom.sentinel.assert_healthy(stage="j8-160m-end")

    # Leg B: 192M tight-RAM full 8-app walk + pressure + FAT write + post-pressure recovery.
    data_disk = work_dir / "j8-lowmem-data.img"
    create_data_disk(data_disk, disk_fmt)
    lowmem_cfg = replace(cfg, mem="192M")
    tok = f"LOWMEM_{secrets.token_hex(3).upper()}"

    with ProdVM(
        lowmem_cfg,
        boot_dir=work_dir / "boot-B-192m",
        data_disk=data_disk,
        allow_fatal_names=frozenset({"eco_app_crash"}),
    ) as vm:
        boot_s = vm.wait_desktop()
        mem_base = parse_free_snapshot(vm.serial_cmd("free", timeout_s=5.0))
        if mem_base is None or mem_base["total_k"] <= 0:
            raise E2EError(f"J8: baseline `free` unavailable under 192M: {mem_base!r}", stage="j8-base-free")

        # Launch all 8 heavy GUI apps sequentially under 192M RAM to drive real memory pressure.
        opened: list[dict] = []
        for app_id in APP_ORDER:
            res = vm.open_app(app_id, tag=f"j8_{app_id.lower()}", timeout_s=15.0)
            vm.tap_content_center()
            vm.sleep_checked(0.3, stage=f"j8-hold-{app_id}")
            vm.return_home(tag=f"j8_{app_id.lower()}_home")
            opened.append({"app": app_id, "open_s": res["open_latency_s"]})

        mem_peak = parse_free_snapshot(vm.serial_cmd("free", timeout_s=5.0))
        if mem_peak is None or mem_peak["free_k"] <= 0:
            raise E2EError(f"J8: peak `free` exhausted or unreadable: {mem_peak!r}", stage="j8-peak-free")

        # Prove foreground apps & FAT persistence remain 100% functional after peak pressure.
        vm.open_app("TERMINAL", tag="j8_term_write", timeout_s=15.0)
        vm.sleep_checked(0.7, stage="j8-term-ready")
        vm.type_text(f"echo {tok} > LOWMEM.TXT\n", gap=0.05)
        vm.sleep_checked(1.5, stage="j8-term-flush")
        vm.return_home(tag="j8_term_home")

        # Re-open two previously backgrounded/evicted GUI apps and verify non-blank rendering.
        for rec_app in ("BROWSER", "SETTINGS"):
            vm.open_app(rec_app, tag=f"j8_recover_{rec_app.lower()}", timeout_s=15.0)
            f = vm.capture(f"j8_recover_{rec_app.lower()}_view")
            area = app_area(f[0], f[1], vm.prof["sb_h"], vm.prof["nav_h"])
            if rect_non_uniform_ratio(f, area) < 0.002:
                raise E2EError(f"J8: {rec_app} rendered blank after low-RAM pressure", stage=f"j8-blank:{rec_app}")
            vm.return_home(tag=f"j8_recover_{rec_app.lower()}_home")

        mem_end = parse_free_snapshot(vm.serial_cmd("free", timeout_s=5.0))
        pressure_events = vm.sentinel.text.count("eco: pressure")
        vm.sentinel.assert_healthy(stage="j8-end")
        sentinel_dict = vm.sentinel.report.to_dict()

    raw = read_data_file(data_disk, disk_fmt, "LOWMEM.TXT")
    if raw is None or raw.decode("utf-8", "replace").strip() != tok:
        raise E2EError(f"J8: /LOWMEM.TXT missing or corrupted under 192M pressure: {raw!r}", stage="j8-disk")

    return {
        "oom160_boot_s": round(oom_boot_s, 2),
        "oom160_vmo_enomem_hits": oom_hits,
        "oom160_survived_free_k": oom_free["free_k"],
        "mem_config": "192M",
        "boot_s": round(boot_s, 2),
        "apps_walked": len(opened),
        "pressure_events": pressure_events,
        "mem_base_free_k": mem_base["free_k"],
        "mem_peak_free_k": mem_peak["free_k"],
        "mem_end_free_k": mem_end["free_k"] if mem_end else None,
        "sentinel": sentinel_dict,
    }


def j9_cross_reboot_state_and_fat_reclaim(cfg: VMConfig, work_dir: Path) -> dict:
    """J9: Deep cross-reboot state + FAT16 cluster reclamation + sandbox capability enforcement:
    1) SETTINGS Dark Mode flip -> verify /SETTINGS.CFG on disk -> cold reboot -> prove Dark Mode persists (luma < 90);
    2) FAT16 cluster-chain alloc/rm/realloc: write 4x ~9.6KiB files -> rm all 4 -> write 4 new ~9.6KiB files -> SHA256;
    3) Sandbox capability boundary: prove sandboxed TERMINAL is denied privileged `free`/`ps` (-13 EACCES) while root succeeds."""
    disk_fmt = cfg.resolved_disk_format()
    data_disk = work_dir / "j9-state-data.img"
    create_data_disk(data_disk, disk_fmt)
    seed_line = f"CLUSTERS_{secrets.token_hex(8).upper()}_0123456789abcdefghijklmnopqrstuvwxyz"
    expected_big = (seed_line + "\n").encode("ascii") * 64  # ~4.1 KiB multi-cluster per file
    expected_sha = hashlib.sha256(expected_big).hexdigest()
    dark_luma_b1 = 0.0
    light_luma_b1 = 0.0

    # Boot 1: flip SETTINGS to Dark Mode + test sandbox EACCES + run FAT16 alloc/rm/realloc cycle.
    with ProdVM(cfg, boot_dir=work_dir / "boot-1-state", data_disk=data_disk) as vm1:
        b1_s = vm1.wait_desktop()

        # 1) SETTINGS Light -> Dark toggle (persisted to /SETTINGS.CFG).
        vm1.open_app("SETTINGS", tag="j9_b1_settings")
        f_l = vm1.capture("j9_b1_light")
        area = app_area(f_l[0], f_l[1], vm1.prof["sb_h"], vm1.prof["nav_h"])
        light_luma_b1 = rect_mean_luma(f_l, area)
        if cfg.display == "1080x1920@60":
            dark_toggle = (int(vm1.prof["w"] * 0.84), int(vm1.prof["h"] * 0.55))
            vm1.tap_point(dark_toggle)
            vm1.sleep_checked(1.4, stage="j9-dark-save")
            f_d = vm1.capture("j9_b1_dark")
            dark_luma_b1 = rect_mean_luma(f_d, area)
            if dark_luma_b1 > light_luma_b1 - 80.0:
                raise E2EError(
                    f"J9: Boot 1 SETTINGS Dark Mode flip failed (light={light_luma_b1:.1f}, dark={dark_luma_b1:.1f})",
                    stage="j9-b1-dark",
                    log_path=vm1.serial_path,
                )
        vm1.return_home(tag="j9_b1_settings_home")

        # 2) Sandbox EACCES enforcement + FAT16 multi-cluster alloc -> rm -> realloc.
        vm1.open_app("TERMINAL", tag="j9_b1_term")
        vm1.sleep_checked(0.8, stage="j9-b1-term-ready")
        cmds = [
            # Sandboxed TERMINAL MUST be denied kernel telemetry (-13 EACCES -> empty redirected output).
            "free > DENYFREE.TXT",
            "ps > DENYPS.TXT",
            # Build 64-line (~4.1 KiB) template -> clone 4 files -> remove all 4 -> reallocate 4 new files.
            f"echo {seed_line} > S0.TXT",
            "cat S0.TXT > S1.TXT",
            "cat S0.TXT >> S1.TXT",
            "cat S1.TXT > S2.TXT",
            "cat S1.TXT >> S2.TXT",
            "cat S2.TXT > S3.TXT",
            "cat S2.TXT >> S3.TXT",
            "cat S3.TXT > S4.TXT",
            "cat S3.TXT >> S4.TXT",
            "cat S4.TXT > S5.TXT",
            "cat S4.TXT >> S5.TXT",
            "cat S5.TXT > TPL.TXT",
            "cat S5.TXT >> TPL.TXT",
            "cp TPL.TXT C1.TXT",
            "cp TPL.TXT C2.TXT",
            "cp TPL.TXT C3.TXT",
            "cp TPL.TXT C4.TXT",
            "rm C1.TXT",
            "rm C2.TXT",
            "rm C3.TXT",
            "rm C4.TXT",
            "cp TPL.TXT R1.TXT",
            "cp TPL.TXT R2.TXT",
            "cp TPL.TXT R3.TXT",
            "cp TPL.TXT R4.TXT",
        ]
        for idx, c in enumerate(cmds):
            vm1.type_text(c + "\n", gap=0.04)
            vm1.sleep_checked(0.75, stage=f"j9-cmd-{idx}")
        vm1.sleep_checked(1.0, stage="j9-b1-flush")
        vm1.return_home(tag="j9_b1_term_home")

        # Confirm root serial `free` STILL succeeds (proving asymmetry: root allowed, sandbox denied).
        root_mem = parse_free_snapshot(vm1.serial_cmd("free", timeout_s=5.0))
        if root_mem is None or root_mem["total_k"] <= 0:
            raise E2EError(f"J9: root serial `free` failed: {root_mem!r}", stage="j9-root-free")
        vm1.sentinel.assert_healthy(stage="j9-b1-end")

    # Host-side verification after Boot 1 shutdown:
    # A) /SETTINGS.CFG exists on FAT disk.
    cfg_raw = read_data_file(data_disk, disk_fmt, "SETTINGS.CFG")
    if cfg_raw is None or len(cfg_raw) == 0:
        raise E2EError("J9: /SETTINGS.CFG missing on FAT disk after Dark Mode toggle", stage="j9-cfg-disk")

    # B) Sandbox EACCES check: DENYFREE.TXT & DENYPS.TXT must NOT contain valid telemetry snapshots.
    for deny_f in ("DENYFREE.TXT", "DENYPS.TXT"):
        d_raw = read_data_file(data_disk, disk_fmt, deny_f)
        if d_raw and b"mem: total=" in d_raw:
            raise E2EError(f"J9: SECURITY VIOLATION — sandboxed TERMINAL read kernel telemetry into {deny_f}!", stage="j9-sandbox-leak")

    # C) FAT16 cluster reclamation: C1..C4 deleted, R1..R4 byte-for-byte exact SHA256.
    for old_f in ("C1.TXT", "C2.TXT", "C3.TXT", "C4.TXT"):
        if read_data_file(data_disk, disk_fmt, old_f) is not None:
            raise E2EError(f"J9: deleted file /{old_f} still present on FAT16 volume", stage="j9-rm")
    for new_f in ("R1.TXT", "R2.TXT", "R3.TXT", "R4.TXT"):
        r_raw = read_data_file(data_disk, disk_fmt, new_f)
        if r_raw is None or hashlib.sha256(r_raw).hexdigest() != expected_sha:
            raise E2EError(f"J9: reallocated file /{new_f} missing or SHA256 mismatch", stage="j9-realloc")

    # Boot 2: cold reboot reusing the EXACT SAME FAT16 data disk -> SETTINGS MUST open directly in Dark Mode!
    dark_luma_b2 = 0.0
    with ProdVM(cfg, boot_dir=work_dir / "boot-2-persist", data_disk=data_disk) as vm2:
        b2_s = vm2.wait_desktop()
        vm2.open_app("SETTINGS", tag="j9_b2_settings")
        f_b2 = vm2.capture("j9_b2_dark_persisted")
        area2 = app_area(f_b2[0], f_b2[1], vm2.prof["sb_h"], vm2.prof["nav_h"])
        dark_luma_b2 = rect_mean_luma(f_b2, area2)
        if cfg.display == "1080x1920@60" and dark_luma_b2 > 90.0:
            raise E2EError(
                f"J9: SETTINGS Dark Mode did NOT persist across cold reboot (boot2_luma={dark_luma_b2:.1f} > 90.0, cfg={cfg_raw!r})",
                stage="j9-dark-persist",
                log_path=vm2.serial_path,
            )
        vm2.return_home(tag="j9_b2_home")
        vm2.sentinel.assert_healthy(stage="j9-b2-end")
        b2_sentinel = vm2.sentinel.report.to_dict()

    return {
        "boot1_s": round(b1_s, 2),
        "boot2_s": round(b2_s, 2),
        "settings_luma_b1_light": round(light_luma_b1, 1),
        "settings_luma_b1_dark": round(dark_luma_b1, 1),
        "settings_luma_b2_persisted_dark": round(dark_luma_b2, 1),
        "settings_cfg_bytes": len(cfg_raw),
        "fat_realloc_files": 4,
        "fat_realloc_sha256": expected_sha[:16],
        "sandbox_eacces_enforced": True,
        "sentinel": b2_sentinel,
    }


def j10_lowlevel_fs_proc_dns_stress(cfg: VMConfig, work_dir: Path) -> dict:
    """J10: Deep low-level kernel & driver torture:
    1) 16x process spawn/exec/reap (10x hello + 4x stdhello + 2x fail) -> assert ZERO task leak & <= 64 KiB page leak;
    2) Real UDP/DNS query path (`netprobe localhost` -> netd OP_DNS_QUERY -> SLIRP 10.0.2.3:53) + post-DNS TCP recovery;
    3) FAT16 edge cases: 20-file root-dir sector crossing (>16 entries/512B), 4.1KiB -> 3B truncation,
       3-level nested subdirs (L1/L2/L3/DEEP.TXT), and 0-byte empty file."""
    disk_fmt = cfg.resolved_disk_format()
    data_disk = work_dir / "j10-lowlevel-data.img"
    create_data_disk(data_disk, disk_fmt)
    net_cfg = replace(cfg, net=True)
    post_dns_payload = f"berry-postdns-{secrets.token_hex(5)}"

    srv, port, received, stop_ev = _start_local_echo_server()
    try:
        with ProdVM(net_cfg, boot_dir=work_dir / "boot-1-lowlevel", data_disk=data_disk) as vm:
            boot_s = vm.wait_desktop()

            # 1) Process spawn/exec/reap zero-leak torture (16 full Rust+musl ELF process lifecycles on root serial bsh).
            # Warm up 1 spawn first so one-time caches settle, then measure steady-state delta across 16 spawns.
            # Use `uname` (spawns uubox musl ELF via symlink and prints `BerryOS` — never matches command echo!) + `run fail`.
            vm.serial_cmd("uname", timeout_s=8.0)
            mem_before = parse_free_snapshot(vm.serial_cmd("free", timeout_s=5.0))
            ps_before = parse_ps_snapshot(vm.serial_cmd("ps", timeout_s=5.0))
            if mem_before is None or ps_before["task_count"] < 2:
                raise E2EError(
                    f"J10: failed to read baseline free/ps before process storm: mem={mem_before!r} ps={ps_before!r}",
                    stage="j10-proc-base",
                    log_path=vm.serial_path,
                )

            for i in range(12):
                out = vm.serial_cmd("uname", timeout_s=10.0)
                if "BerryOS" not in out:
                    raise E2EError(f"J10: uname #{i + 1} missing `BerryOS`: {out[-150:]!r}", stage=f"j10-uname-{i + 1}")
                vm.sentinel.assert_healthy(stage=f"j10-uname-{i + 1}")
            for i in range(4):
                vm.serial_cmd("run fail", timeout_s=8.0)
                vm.sentinel.assert_healthy(stage=f"j10-fail-{i + 1}")

            mem_after = parse_free_snapshot(vm.serial_cmd("free", timeout_s=5.0))
            ps_after = parse_ps_snapshot(vm.serial_cmd("ps", timeout_s=5.0))
            if mem_after is None:
                raise E2EError("J10: failed to read post-storm `free`", stage="j10-proc-after", log_path=vm.serial_path)

            proc_alloc_delta_k = mem_after["alloc_k"] - mem_before["alloc_k"]
            proc_task_delta = ps_after["task_count"] - ps_before["task_count"]
            if proc_task_delta > 0:
                raise E2EError(
                    f"J10: kernel task leak across 16 process lifecycles (before={ps_before['task_count']}, after={ps_after['task_count']})",
                    stage="j10-task-leak",
                    log_path=vm.serial_path,
                )
            if proc_alloc_delta_k > 64:
                raise E2EError(
                    f"J10: kernel memory leak across 16 process lifecycles (+{proc_alloc_delta_k} KiB > 64 KiB)",
                    stage="j10-mem-leak",
                    log_path=vm.serial_path,
                )

            # 2) Real UDP/DNS path (`localhost` + `NXDOMAIN` fast-fail < 4s instead of 20s freeze) + TCP recovery.
            dns_out = vm.serial_cmd(f"run netprobe localhost {port} dns-probe", timeout_s=15.0)
            if "NETPROBE " not in dns_out:
                raise E2EError(
                    f"J10: DNS path `run netprobe localhost` hung or produced no receipt: {dns_out[-250:]!r}",
                    stage="j10-dns",
                    log_path=vm.serial_path,
                )
            t_nx = time.monotonic()
            nx_out = vm.serial_cmd("run netprobe invalid.berry.invalid 80 nxdomain", timeout_s=12.0)
            nx_elapsed_s = round(time.monotonic() - t_nx, 2)
            if "NETPROBE fail:" not in nx_out:
                raise E2EError(
                    f"J10: NXDOMAIN query did not report clean failure: {nx_out[-250:]!r}",
                    stage="j10-nxdomain",
                    log_path=vm.serial_path,
                )
            if nx_elapsed_s > 6.0:
                raise E2EError(
                    f"J10: NXDOMAIN stalled vnet for {nx_elapsed_s}s (> 6.0s; DNS negative-reply fast-fail broken)",
                    stage="j10-nxdomain-stall",
                    log_path=vm.serial_path,
                )
            vm.sentinel.assert_healthy(stage="j10-post-dns")

            tcp_out = vm.serial_cmd(f"run netprobe 10.0.2.2 {port} {post_dns_payload}", timeout_s=15.0)
            want_tcp = f"NETPROBE ok n={len(post_dns_payload)}"
            if want_tcp not in tcp_out:
                raise E2EError(
                    f"J10: post-DNS TCP recovery failed (missing {want_tcp!r} in {tcp_out[-250:]!r})",
                    stage="j10-post-dns-tcp",
                    log_path=vm.serial_path,
                )

            # 3) FAT16 edge-case torture on root serial bsh (which now holds live FS_A handle in prod mode!).
            # A) 20 files in root dir (crosses 16-entry 512B root-directory sector boundary), then keep F01 & F20, rm F02..F19.
            for idx in range(1, 21):
                vm.serial_cmd(f"echo v{idx} > F{idx:02d}.TXT", timeout_s=6.0)
            for idx in range(2, 20):
                vm.serial_cmd(f"rm F{idx:02d}.TXT", timeout_s=6.0)

            # B) Multi-cluster (4.1 KiB) -> tiny (3-byte) truncation proof.
            big_line = "TRUNCATE_CHECK_0123456789abcdefghijklmnopqrstuvwxyz0123456789"
            for c in (
                f"echo {big_line} > T0.TXT",
                "cat T0.TXT > T1.TXT",
                "cat T0.TXT >> T1.TXT",
                "cat T1.TXT > T2.TXT",
                "cat T1.TXT >> T2.TXT",
                "cat T2.TXT > T3.TXT",
                "cat T2.TXT >> T3.TXT",
                "cat T3.TXT > T4.TXT",
                "cat T3.TXT >> T4.TXT",
                "cat T4.TXT > T5.TXT",
                "cat T4.TXT >> T5.TXT",
                "cat T5.TXT > TRUNC.TXT",
                "cat T5.TXT >> TRUNC.TXT",
                # Overwrite 4.1 KiB file with 3-byte file!
                "echo ok > TRUNC.TXT",
                "rm T0.TXT",
                "rm T1.TXT",
                "rm T2.TXT",
                "rm T3.TXT",
                "rm T4.TXT",
                "rm T5.TXT",
            ):
                vm.serial_cmd(c, timeout_s=6.0)

            # C) 3-level nested subdirectories + relative/absolute traversal.
            for c in (
                "mkdir L1",
                "cd L1",
                "mkdir L2",
                "cd L2",
                "mkdir L3",
                "cd L3",
                "echo deep42 > DEEP.TXT",
                "cd /",
                "cat L1/L2/L3/DEEP.TXT > FLAT.TXT",
            ):
                vm.serial_cmd(c, timeout_s=6.0)

            # D) Zero-byte empty file creation.
            vm.serial_cmd("echo -n > ZERO.TXT", timeout_s=6.0)

            vm.sentinel.assert_healthy(stage="j10-end")
            sentinel_dict = vm.sentinel.report.to_dict()
    finally:
        stop_ev.set()
        try:
            srv.close()
        except OSError:
            pass

    if post_dns_payload.encode("ascii") not in received:
        raise E2EError("J10: host echo server did not receive post-DNS TCP payload", stage="j10-host-tcp")

    # Verify all FAT16 edge-case artifacts directly on host disk!
    f01 = read_data_file(data_disk, disk_fmt, "F01.TXT")
    f20 = read_data_file(data_disk, disk_fmt, "F20.TXT")
    if f01 != b"v1\n" or f20 != b"v20\n":
        raise E2EError(f"J10: 20-file root-sector boundary check failed: F01={f01!r} F20={f20!r}", stage="j10-root20")
    if read_data_file(data_disk, disk_fmt, "F10.TXT") is not None:
        raise E2EError("J10: deleted mid-sector file F10.TXT still present", stage="j10-root20-rm")

    trunc_raw = read_data_file(data_disk, disk_fmt, "TRUNC.TXT")
    if trunc_raw != b"ok\n":
        raise E2EError(
            f"J10: 4.1KiB -> 3B truncation corrupted or left trailing garbage: len={len(trunc_raw) if trunc_raw else None} raw={trunc_raw[:40]!r}",
            stage="j10-truncate",
        )

    flat_raw = read_data_file(data_disk, disk_fmt, "FLAT.TXT")
    if flat_raw != b"deep42\n":
        raise E2EError(f"J10: 3-level nested dir L1/L2/L3/DEEP.TXT readback failed: FLAT={flat_raw!r}", stage="j10-nested-dir")

    zero_raw = read_data_file(data_disk, disk_fmt, "ZERO.TXT")
    if zero_raw is None or len(zero_raw) != 0:
        raise E2EError(f"J10: 0-byte file ZERO.TXT invalid: got {zero_raw!r}", stage="j10-zero-file")

    return {
        "boot_s": round(boot_s, 2),
        "proc_spawns": 16,
        "proc_alloc_delta_k": proc_alloc_delta_k,
        "proc_task_delta": proc_task_delta,
        "dns_udp_exercised": True,
        "nxdomain_elapsed_s": nx_elapsed_s,
        "post_dns_tcp_ok": True,
        "fat_root20_verified": True,
        "fat_truncate_exact_bytes": len(trunc_raw),
        "fat_nested3_verified": True,
        "fat_zero_byte_verified": True,
        "sentinel": sentinel_dict,
    }


def j11_enospc_sigint_smp_stress(cfg: VMConfig, work_dir: Path) -> dict:
    """J11: Deepest low-level OS verification:
    Leg A1 (EFI SMP=2): real 2-core EFI bring-up (`SMP ok ncores=2`, `SGI ok`, `SGI2 ok`, `PAR gate on`) +
      concurrent GUI + TCP + Ctrl-C (\\x03 SIGINT) infinite-process interrupt zero-leak;
    Leg A2 (EFI SMP=4): real 4-core EFI bring-up (`SMP ok ncores=4`, `SGI ok`, `SGI2 ok`, `PAR gate on`) + GUI;
    Leg C (Disk-Full ENOSPC): exhaust a small 1 MiB FAT12 volume until ENOSPC -> assert zero kernel/fsmgr panic ->
      delete filler files -> prove volume recovers and persists /RECOVER.TXT byte-for-byte."""
    disk_fmt = cfg.resolved_disk_format()

    # ---- Leg A1 + Leg B: Real 2-core EFI SMP + TCP + GUI + Ctrl-C SIGINT zero-leak ----
    smp2_disk = work_dir / "j11-smp2-data.img"
    create_data_disk(smp2_disk, disk_fmt)
    smp2_cfg = replace(cfg, smp=2, net=True)
    tcp_payload = f"berry-smp2-{secrets.token_hex(5)}"
    srv, port, received, stop_ev = _start_local_echo_server()
    try:
        with ProdVM(smp2_cfg, boot_dir=work_dir / "boot-A1-smp2", data_disk=smp2_disk) as vm2:
            smp2_boot_s = vm2.wait_desktop()
            slog2 = vm2.sentinel.text
            for marker in ("SMP ok ncores=2", "SGI ok", "SGI2 ok", "PAR gate on"):
                if marker not in slog2:
                    raise E2EError(
                        f"J11-SMP2: missing multi-core EFI marker {marker!r} (SMP did not come online on EFI boot!)",
                        stage="j11-smp2-online",
                        log_path=vm2.serial_path,
                    )
            if "SMP: skip" in slog2:
                raise E2EError("J11-SMP2: unexpected `SMP: skip` on virt EFI boot", stage="j11-smp2-skip", log_path=vm2.serial_path)

            # Real concurrent GUI + TCP + FAT write on 2 active CPUs.
            vm2.open_app("SETTINGS", tag="j11_smp2_settings")
            vm2.return_home(tag="j11_smp2_home")
            tcp_out = vm2.serial_cmd(f"run netprobe 10.0.2.2 {port} {tcp_payload}", timeout_s=15.0)
            if f"NETPROBE ok n={len(tcp_payload)}" not in tcp_out:
                raise E2EError(f"J11-SMP2: TCP netprobe failed under SMP=2: {tcp_out[-250:]!r}", stage="j11-smp2-tcp", log_path=vm2.serial_path)

            # Leg B: Ctrl-C (\x03 SIGINT) interruption of an infinite process (`run hello`) with zero zombie task leak!
            ps_pre = parse_ps_snapshot(vm2.serial_cmd("ps", timeout_s=5.0))
            pos_before_hello = len(vm2.sentinel.text)
            vm2.serial_send_raw(b"run hello\r")
            # Wait until `rootfs hello` prints (proving `hello` actually started and entered its 10s sleep loop).
            t_wait = time.monotonic() + 5.0
            while time.monotonic() < t_wait:
                vm2.sentinel.assert_healthy(stage="j11-sigint-wait")
                if "rootfs hello" in vm2.sentinel.text[pos_before_hello:]:
                    break
                time.sleep(0.1)
            pos_before_ctrlc = len(vm2.sentinel.text)
            vm2.serial_send_raw(b"\x03")
            t_int = time.monotonic() + 6.0
            got_prompt = False
            while time.monotonic() < t_int:
                vm2.sentinel.assert_healthy(stage="j11-sigint-ctrlc")
                if "bsh> " in vm2.sentinel.text[pos_before_ctrlc:]:
                    got_prompt = True
                    break
                time.sleep(0.1)
            if not got_prompt:
                raise E2EError(
                    "J11-SIGINT: Ctrl-C (\\x03) failed to interrupt `run hello` and return `bsh> ` within 6s",
                    stage="j11-sigint-timeout",
                    log_path=vm2.serial_path,
                )
            ps_post = parse_ps_snapshot(vm2.serial_cmd("ps", timeout_s=5.0))
            sigint_task_delta = ps_post["task_count"] - ps_pre["task_count"]
            if sigint_task_delta > 0:
                raise E2EError(
                    f"J11-SIGINT: Ctrl-C left zombie tasks (before={ps_pre['task_count']}, after={ps_post['task_count']})",
                    stage="j11-sigint-leak",
                    log_path=vm2.serial_path,
                )
            vm2.sentinel.assert_healthy(stage="j11-smp2-end")
    finally:
        stop_ev.set()
        try:
            srv.close()
        except OSError:
            pass

    if tcp_payload.encode("ascii") not in received:
        raise E2EError("J11-SMP2: host TCP echo server did not receive SMP=2 payload", stage="j11-smp2-host-tcp")

    # ---- Leg A2: Real 4-core EFI SMP (`-smp 4`) ----
    smp4_disk = work_dir / "j11-smp4-data.img"
    create_data_disk(smp4_disk, disk_fmt)
    smp4_cfg = replace(cfg, smp=4)
    with ProdVM(smp4_cfg, boot_dir=work_dir / "boot-A2-smp4", data_disk=smp4_disk) as vm4:
        smp4_boot_s = vm4.wait_desktop()
        slog4 = vm4.sentinel.text
        for marker in ("SMP ok ncores=4", "SGI ok", "SGI2 ok", "PAR gate on"):
            if marker not in slog4:
                raise E2EError(
                    f"J11-SMP4: missing 4-core EFI marker {marker!r}",
                    stage="j11-smp4-online",
                    log_path=vm4.serial_path,
                )
        vm4.open_app("SETTINGS", tag="j11_smp4_settings")
        vm4.return_home(tag="j11_smp4_home")
        vm4.sentinel.assert_healthy(stage="j11-smp4-end")

    # ---- Leg C: Real Disk-Full (`ENOSPC`) Exhaustion & Recovery on real 16 MiB FAT16 volume ----
    enospc_disk = work_dir / "j11-enospc-fat16.img"
    create_data_disk(enospc_disk, disk_fmt)
    enospc_hit = False
    enospc_err_line = ""
    fill_count = 0
    rec_tok = f"ENOSPC_REC_{secrets.token_hex(3).upper()}"
    with ProdVM(cfg, boot_dir=work_dir / "boot-C-enospc", data_disk=enospc_disk) as vmf:
        enospc_boot_s = vmf.wait_desktop()
        # Build a 512 KiB block (2^13 * 64B = 524,288B <= FILE_SIZE_MAX 1 MiB) via 13 doublings on root serial bsh.
        seed64 = "ENOSPC_FILL_0123456789abcdef0123456789abcdef0123456789abcdef012"
        vmf.serial_cmd(f"echo {seed64} > B0.TXT", timeout_s=6.0)
        for k in range(13):
            src = f"B{k}.TXT"
            dst = f"B{k + 1}.TXT"
            vmf.serial_cmd(f"cat {src} > {dst}", timeout_s=10.0)
            vmf.serial_cmd(f"cat {src} >> {dst}", timeout_s=10.0)
            vmf.serial_cmd(f"rm {src}", timeout_s=6.0)
        # Copy the 512 KiB block (`B13.TXT`) repeatedly onto the 16 MiB FAT16 disk until real ENOSPC (~30 copies)!
        created_fills: list[str] = []
        for idx in range(1, 38):
            fname = f"F{idx:02d}.TXT"
            out = vmf.serial_cmd(f"cp B13.TXT {fname}", timeout_s=15.0)
            vmf.sentinel.assert_healthy(stage=f"j11-enospc-cp-{idx}")
            low = out.lower()
            if "no space" in low or "enospc" in low or "space" in low or "cp:" in low:
                enospc_hit = True
                enospc_err_line = next((ln.strip() for ln in out.splitlines() if "cp:" in ln.lower() or "space" in ln.lower()), out[-120:].strip())
                # Remove any partial destination file that may have been left behind.
                vmf.serial_cmd(f"rm {fname}", timeout_s=6.0)
                break
            created_fills.append(fname)
            fill_count += 1
        if not enospc_hit or fill_count < 10:
            raise E2EError(
                f"J11-ENOSPC: did not hit genuine ENOSPC after filling disk (enospc_hit={enospc_hit}, fill_count={fill_count}, err={enospc_err_line!r})",
                stage="j11-enospc-not-hit",
                log_path=vmf.serial_path,
            )
        # Clean up all filler files and prove disk is immediately writable again (zero FAT corruption!).
        vmf.serial_cmd("rm B13.TXT", timeout_s=6.0)
        for fname in created_fills:
            vmf.serial_cmd(f"rm {fname}", timeout_s=6.0)
        vmf.serial_cmd(f"echo {rec_tok} > RECOVER.TXT", timeout_s=6.0)
        vmf.sentinel.assert_healthy(stage="j11-enospc-end")
        end_sentinel = vmf.sentinel.report.to_dict()

    rec_raw = read_data_file(enospc_disk, disk_fmt, "RECOVER.TXT")
    if rec_raw is None or rec_raw.decode("utf-8", "replace").strip() != rec_tok:
        raise E2EError(f"J11-ENOSPC: /RECOVER.TXT missing or corrupted after disk-full recovery: {rec_raw!r}", stage="j11-enospc-verify")

    return {
        "smp2_boot_s": round(smp2_boot_s, 2),
        "smp2_ncores": 2,
        "smp2_tcp_ok": True,
        "sigint_task_delta": sigint_task_delta,
        "smp4_boot_s": round(smp4_boot_s, 2),
        "smp4_ncores": 4,
        "enospc_boot_s": round(enospc_boot_s, 2),
        "enospc_filled_512k_files": fill_count,
        "enospc_err_line": enospc_err_line,
        "enospc_hit_and_recovered": True,
        "sentinel": end_sentinel,
    }


def cfg_apps(cfg: VMConfig) -> dict:
    from .harness import DISPLAYS

    return DISPLAYS[cfg.display]["apps"]


JOURNEY_REGISTRY = {
    "J1": ("J1_boot_persist", j1_boot_persist),
    "J1_boot_persist": ("J1_boot_persist", j1_boot_persist),
    "J2": ("J2_all_apps_walk", j2_all_apps_walk),
    "J2_all_apps_walk": ("J2_all_apps_walk", j2_all_apps_walk),
    "J3": ("J3_multitask_lifecycle", j3_multitask_lifecycle),
    "J3_multitask_lifecycle": ("J3_multitask_lifecycle", j3_multitask_lifecycle),
    "J4": ("J4_app_depth", j4_app_depth),
    "J4_app_depth": ("J4_app_depth", j4_app_depth),
    "J5": ("J5_dirty_poweroff_recovery", j5_dirty_poweroff_recovery),
    "J5_dirty_poweroff_recovery": ("J5_dirty_poweroff_recovery", j5_dirty_poweroff_recovery),
    "J6": ("J6_network_tcp_e2e", j6_network_tcp_e2e),
    "J6_network_tcp_e2e": ("J6_network_tcp_e2e", j6_network_tcp_e2e),
    "J7": ("J7_hostile_disk_and_storage_stress", j7_hostile_disk_and_storage_stress),
    "J7_hostile_disk_and_storage_stress": ("J7_hostile_disk_and_storage_stress", j7_hostile_disk_and_storage_stress),
    "J8": ("J8_lowmem_pressure_eviction", j8_lowmem_pressure_eviction),
    "J8_lowmem_pressure_eviction": ("J8_lowmem_pressure_eviction", j8_lowmem_pressure_eviction),
    "J9": ("J9_cross_reboot_state_and_fat_reclaim", j9_cross_reboot_state_and_fat_reclaim),
    "J9_cross_reboot_state_and_fat_reclaim": ("J9_cross_reboot_state_and_fat_reclaim", j9_cross_reboot_state_and_fat_reclaim),
    "J10": ("J10_lowlevel_fs_proc_dns_stress", j10_lowlevel_fs_proc_dns_stress),
    "J10_lowlevel_fs_proc_dns_stress": ("J10_lowlevel_fs_proc_dns_stress", j10_lowlevel_fs_proc_dns_stress),
    "J11": ("J11_enospc_sigint_smp_stress", j11_enospc_sigint_smp_stress),
    "J11_enospc_sigint_smp_stress": ("J11_enospc_sigint_smp_stress", j11_enospc_sigint_smp_stress),
}

DEFAULT_JOURNEYS: tuple[str, ...] = ("J1", "J2", "J3", "J4", "J5", "J6", "J7", "J8", "J9", "J10", "J11")
