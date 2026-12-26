#!/usr/bin/env python3
"""非特权 app 验签分流与 product-locked 顺序合同（宿主合成门）。

本工具不伪造客机靴证据：它读取现行 PRELOADS/装载顺序源码，并以确定性串口日志
矩阵对拍两个真实分流合同：

* 特权 APPDEMO 载荷改变先过 content gate，dev/locked 都是 ``content denied``，
  不应出现 sig bad/refused 或 app spawn；
* 非特权 APPQUIET 载荷改变绕过 content gate，进入 P3：dev 为 sig bad 后继续
  spawn，product-locked 为 sig bad → sig-refused，零 app up/CLICK。

APP_SPAWN 的 MMS 腿同样只做顺序合同（合成日志），不把合成结果冒充 EFI 实靴。
真实 APP_SPAWN 靴级验证仍由后续设备腿负责。

用法：
  python3 tools/smoke-nonpriv-signed-app.py --self-test
  python3 tools/smoke-nonpriv-signed-app.py

回执 schema = berry.admission-nonpriv.v1。
"""
from __future__ import annotations

import json
import re
import sys
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PRELOADS = ROOT / "user/bins/svcmgr/src/preloads.rs"
SVMGR = ROOT / "user/bins/svcmgr/src/main.rs"
MANIFEST = ROOT / "tools/rootfs-manifest.toml"
SMOKE_SIGNED = ROOT / "tools/smoke-signed-app.py"

TARGET_PRIV = "APPDEMO"
TARGET_NONPRIV = "APPQUIET"
SPAWN_TARGET = "MMS"


class ContractError(AssertionError):
    pass


def require(ok: bool, msg: str) -> None:
    if not ok:
        raise ContractError(msg)


def source_contract(preloads: str, svcmgr: str, manifest: str, signed_smoke: str) -> dict:
    """对拍源码锚，避免测试只凭自造日志自证。"""
    privileged = set(re.findall(r'\("([A-Z0-9]+)",\s*"bin/[^\"]+",\s*FsGrant::', preloads))
    require(TARGET_PRIV in privileged, "APPDEMO must remain PRELOADS privileged")
    require(TARGET_NONPRIV not in privileged, "APPQUIET must remain non-privileged")
    require(f'"app/{TARGET_PRIV}.bap"' in manifest, "APPDEMO manifest slot missing")
    require(f'"app/{TARGET_NONPRIV}.bap"' in manifest, "APPQUIET manifest slot missing")
    # Boot batch order: content gate -> P3 -> locked refusal -> app launch. Anchors
    # are located inside run_rootfs_child's body only: a whole-file first-occurrence
    # search can re-anchor on an earlier comment or doc string and then pass while the
    # real call order is inverted (or fail on a harmless mention).
    fn_pos = svcmgr.find("fn run_rootfs_child(")
    require(fn_pos >= 0, "run_rootfs_child source anchor missing")
    body = svcmgr[fn_pos:]
    marks = (
        "if !apps[i].content_ok",
        "p3_sig_guard(",
        "if tree_probe::product_locked() && !sig_ok",
        "app_launch(",
    )
    pos = [body.find(mark) for mark in marks]
    require(all(p >= 0 for p in pos), f"missing admission order anchors: {marks}")
    require(pos == sorted(pos), f"admission order inverted: {pos}")
    # APP_SPAWN must have the same product-locked refusal and diagnostic word.
    spawn_pos = svcmgr.find("fn app_serve_spawn")
    require(spawn_pos >= 0, "APP_SPAWN source anchor missing")
    tail = svcmgr[spawn_pos:]
    require("product_locked()" in tail and "ECO_SIG_REFUSED" in tail,
            "APP_SPAWN lacks product-locked refusal anchor")
    # The P3 guard binds the trust anchor as exactly 32 bytes of raw key: a 31/33
    # byte etc/trust-pk is not an anchor (tree_probe::signed_env pins `(pk, 32)`),
    # and berry-verify would otherwise read across the archive entry boundary.
    guard_pos = svcmgr.find("fn p3_sig_guard(")
    require(guard_pos >= 0, "p3_sig_guard source anchor missing")
    require('let Some((pk_off, 32)) = cpio_find(H_ROOTFS, b"etc/trust-pk")' in svcmgr[guard_pos:],
            "p3_sig_guard must require the 32-byte trust anchor")
    require("product-locked" in signed_smoke,
            "existing signed smoke must retain policy leg")
    for marker in ("SIG_OK_MARK", "SIG_BAD_MARK", "SIG_REFUSED_MARK"):
        require(f"{marker} =" in signed_smoke, f"existing signed smoke marker missing: {marker}")
    require("choices=('dev', 'product-locked')" in signed_smoke,
            "existing signed smoke policy choices drifted")
    return {
        "privileged": sorted(privileged),
        "boot_order": marks,
        "app_spawn_policy_anchor": True,
    }


@dataclass(frozen=True)
class AppCase:
    app: str
    privileged: bool
    content_ok: bool
    payload_tampered: bool
    signed: bool = True


def synthetic_boot(policy: str, case: AppCase, *, noise: bool = False) -> bytes:
    """Generate only the deterministic log matrix consumed by this host contract."""
    require(policy in ("dev", "product-locked"), f"bad policy {policy}")
    lines: list[str] = [f"admission: {case.app} content={'ok' if case.content_ok else 'bad'}"]
    if noise:
        lines += ["eco: app APPDEMO sig bad", "app APPDEMO up"]
    if case.privileged and case.payload_tampered:
        lines.append(f"eco: app {case.app} content denied")
        return ("\n".join(lines) + "\n").encode()
    require(case.content_ok, f"synthetic case {case.app} must reach P3")
    bad = case.payload_tampered or not case.signed
    if not bad:
        lines += [f"eco: app {case.app} sig ok", f"app {case.app} up", "APP ok n=1"]
    elif policy == "product-locked":
        lines += [f"eco: app {case.app} sig bad", f"eco: app {case.app} sig-refused"]
    else:
        lines += [f"eco: app {case.app} sig bad", f"app {case.app} up", "APP ok n=1"]
    return ("\n".join(lines) + "\n").encode()


def synthetic_spawn(policy: str, *, tampered: bool = True) -> bytes:
    lines = [f"APP_SPAWN {SPAWN_TARGET}"]
    if not tampered:
        lines += [f"eco: app {SPAWN_TARGET} sig ok", f"app {SPAWN_TARGET} up", "CLICK ok"]
    elif policy == "product-locked":
        lines += [f"eco: app {SPAWN_TARGET} sig bad",
                  f"eco: app {SPAWN_TARGET} sig-refused",
                  f"spawn {SPAWN_TARGET} refused st=4"]
    else:
        lines += [f"eco: app {SPAWN_TARGET} sig bad", f"app {SPAWN_TARGET} up", "CLICK ok"]
    return ("\n".join(lines) + "\n").encode()


def assert_nonpriv_tamper(policy: str, log: bytes) -> None:
    """断言某日志确实来自非特权载荷篡改腿，而非好包回执。"""
    require(f"eco: app {TARGET_NONPRIV} sig bad\n".encode() in log,
            f"{policy}: nonpriv tamper sig bad missing")
    if policy == "product-locked":
        require(f"eco: app {TARGET_NONPRIV} sig-refused\n".encode() in log,
                "locked: nonpriv tamper refusal missing")
        require(f"app {TARGET_NONPRIV} up".encode() not in log,
                "locked: nonpriv tamper spawned")
    else:
        require(f"app {TARGET_NONPRIV} up\n".encode() in log,
                "dev: nonpriv tamper did not continue")


def assert_boot_matrix() -> dict:
    privileged = AppCase(TARGET_PRIV, True, True, True)
    nonpriv = AppCase(TARGET_NONPRIV, False, True, True)
    p = {}
    for policy in ("dev", "product-locked"):
        log_priv = synthetic_boot(policy, privileged)
        require(f"eco: app {TARGET_PRIV} content denied\n".encode() in log_priv,
                f"{policy}: privileged content gate missing")
        require(f"sig bad".encode() not in log_priv and b"sig-refused" not in log_priv,
                f"{policy}: privileged payload reached P3")
        require(f"app {TARGET_PRIV} up".encode() not in log_priv,
                f"{policy}: privileged app spawned")

        log_non = synthetic_boot(policy, nonpriv)
        require(f"eco: app {TARGET_NONPRIV} sig bad\n".encode() in log_non,
                f"{policy}: nonpriv payload did not reach P3")
        if policy == "dev":
            require(f"app {TARGET_NONPRIV} up\n".encode() in log_non,
                    "dev: nonpriv app did not continue after sig bad")
            require(b"sig-refused" not in log_non, "dev: unexpected refusal")
        else:
            require(f"eco: app {TARGET_NONPRIV} sig-refused\n".encode() in log_non,
                    "locked: nonpriv refusal missing")
            require(f"app {TARGET_NONPRIV} up".encode() not in log_non,
                    "locked: nonpriv app spawned")
        p[policy] = {
            "privileged": log_priv.decode(),
            "nonprivileged": log_non.decode(),
        }
    for policy in ("dev", "product-locked"):
        log = synthetic_spawn(policy)
        if policy == "dev":
            require(log.find(b"sig bad") < log.find(b"app MMS up") < log.find(b"CLICK ok"),
                    "dev APP_SPAWN order inverted")
        else:
            require(log.find(b"sig bad") < log.find(b"sig-refused") < log.find(b"st=4"),
                    "locked APP_SPAWN refusal order inverted")
            require(b"app MMS up" not in log and b"CLICK ok" not in log,
                    "locked APP_SPAWN reached app/UI")
        p[policy]["app_spawn"] = log.decode()
    # Target-specific counting must survive unrelated APPDEMO noise.
    noisy = synthetic_boot("product-locked", nonpriv, noise=True)
    require(noisy.count(f"sig-refused".encode()) == 1,
            "global noise polluted nonpriv refusal count")
    require(noisy.count(f"app {TARGET_NONPRIV} up".encode()) == 0,
            "target count failed under global noise")
    return p


def check() -> dict:
    preloads = PRELOADS.read_text(encoding="utf-8")
    svcmgr = SVMGR.read_text(encoding="utf-8")
    manifest = MANIFEST.read_text(encoding="utf-8")
    smoke_signed = SMOKE_SIGNED.read_text(encoding="utf-8")
    source = source_contract(preloads, svcmgr, manifest, smoke_signed)
    matrix = assert_boot_matrix()
    return {
        "schema": "berry.admission-nonpriv.v1",
        "scope": "host-synthetic-contract",
        "privileged_payload": TARGET_PRIV,
        "nonprivileged_payload": TARGET_NONPRIV,
        "app_spawn_target": SPAWN_TARGET,
        "policies": ["dev", "product-locked"],
        "source_order": source["boot_order"],
        "boot_batch": "covered-synthetic",
        "app_spawn": "covered-synthetic",
        "hardware": "NOT_PROVEN",
        "runtime_efi": "NOT_RUN",
        "matrix": matrix,
    }


def self_test() -> int:
    preloads = PRELOADS.read_text(encoding="utf-8")
    svcmgr = SVMGR.read_text(encoding="utf-8")
    manifest = MANIFEST.read_text(encoding="utf-8")
    smoke_signed = SMOKE_SIGNED.read_text(encoding="utf-8")
    base = (preloads, svcmgr, manifest, smoke_signed)
    spawn_mut = svcmgr.rsplit("ECO_SIG_REFUSED", 1)
    require(len(spawn_mut) == 2, "self-test spawn refusal anchor missing")
    spawn_mutated = "ECO_SIG_BAD".join(spawn_mut)
    mutations = [
        ("privileged-swap", preloads.replace('(\"APPDEMO\",', '(\"APPQUIET\",', 1), svcmgr, manifest, smoke_signed),
        ("order-invert", preloads, svcmgr.replace("if !apps[i].content_ok", "app_launch(", 1), manifest, smoke_signed),
        ("policy-leg-drop", preloads, svcmgr, manifest,
         smoke_signed.replace("choices=('dev', 'product-locked')", "choices=('dev',)", 1)),
        ("global-count", preloads, svcmgr, manifest, smoke_signed.replace("SIG_BAD_MARK", "SIG_BAD_MARK_GLOBAL", 1)),
        ("spawn-order", preloads, spawn_mutated, manifest, smoke_signed),
        # Decoy anchors in an earlier comment with the real P3 anchor removed: a
        # whole-file first-occurrence search passes this; the body-scoped search must not.
        ("decoy-anchors", preloads,
         "// if !apps[i].content_ok -> p3_sig_guard( -> if tree_probe::product_locked() && !sig_ok -> app_launch(\n"
         + svcmgr.replace("p3_sig_guard(", "p3_sig_guard_removed(", 1), manifest, smoke_signed),
        # The trust anchor length binding reverted to the old "any length" form: a
        # 31/33-byte etc/trust-pk would be handed to berry-verify as a key.
        ("trust-pk-length", preloads,
         svcmgr.replace("let Some((pk_off, 32)) = cpio_find(H_ROOTFS, b\"etc/trust-pk\")",
                        "let Some((pk_off, _pk_len)) = cpio_find(H_ROOTFS, b\"etc/trust-pk\")", 1),
         manifest, smoke_signed),
    ]
    passed = 0
    for name, *mut in mutations:
        try:
            source_contract(*mut)
        except (ContractError, AssertionError):
            passed += 1
        else:
            raise ContractError(f"mutation {name} was not rejected")
    # 载荷未改却宣称 sig bad：必须被非特权日志合同拒绝，而不是靠源码字面量自证。
    try:
        assert_nonpriv_tamper("dev", synthetic_boot(
            "dev", AppCase(TARGET_NONPRIV, False, True, False)))
    except (ContractError, AssertionError):
        passed += 1
    else:
        raise ContractError("payload-not-tampered mutation was not rejected")
    expected = len(mutations) + 1
    require(passed == expected, f"self-test mutation count {passed}/{expected}")
    # Contract itself must remain green.
    source_contract(*base)
    assert_boot_matrix()
    print(f"nonpriv-admission self-test: {passed} mutations rejected, baseline green")
    return 0


def main() -> int:
    if "--self-test" in sys.argv or "--selftest" in sys.argv:
        return self_test()
    receipt = check()
    print(json.dumps(receipt, ensure_ascii=False, sort_keys=True))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except ContractError as exc:
        print(f"[stderr]\nnonpriv-admission: {exc}", file=sys.stderr)
        raise SystemExit(1)
