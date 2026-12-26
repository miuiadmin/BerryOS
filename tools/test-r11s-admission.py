#!/usr/bin/env python3
"""R11s 四源 release.lock 装配准入与 EL1 / D7 / 零摘要诚实门的宿主回执。

    python3 -B tools/test-r11s-admission.py             # 默认：五面回执，任一红即退 1
    python3 -B tools/test-r11s-admission.py --self-test  # 拆门突变：证明每条拒腿确由该门咬出

夹具一律在 TemporaryDirectory 内合成（板表、产品清单与档位只读复制真仓字节再
变异；锁与四份输入凭空生成），不是实机或仿真验收记录，不升级 R11s 等级。仓内
不伪造 R11s 锁；R11s 保持 L1_ASSEMBLABLE。

五面：
  1. current R11s stays L1：真仓计划携 release_lock{required, ABSENT, L1, stage 0}
     且两次字节相同；板 × 产品 × 本地指纹过 L1 声明；仓内没有 release.lock.toml；
     无锁的真机板计划不得定稿为镜像计划。
  2. EL1 + S4 rejected：entry_el = "el1" 的板拒 compat:t3-microvm 能力与 berry-vmm
     服务——装配器、板 × 锁 × 产品联合口、--local-inputs 口与两个 CLI 皆拒。
  3. D7 + L4 rejected：无 SMMU 的桥板不得被 L4 锁绑定（锁层、板 × 锁门、装配器
     有锁路径三层）；D7 在 L1/L2 仍只是记录。
  4. zero-hash L2/L3/L4 rejected：锁内零摘要、非 L1 板表零摘要披露、真机板零锚
     × 高等级声明皆拒；L1 占位放行，非零锚配经验证的 L3 锁才记 VERIFIED。
  5. same-file four-layer rejected：一份文件冒充四层来源，经 admit_lock_file 与
     装配器皆拒；缺任一层显式输入亦拒。
"""
from __future__ import annotations

import contextlib
import copy
import hashlib
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "tools"
sys.path.insert(0, str(TOOLS))
import board_check  # noqa: E402
import release_lock  # noqa: E402
import berry_assemble as assemble  # noqa: E402
from board_evidence_fixture import fixture, write_assets  # noqa: E402

R11S = "qcom-sdm660-r11s-phone"
BOARD = Path("tools/boards/qcom-sdm660-r11s.toml")
RECIPE = Path("products") / R11S / "product.toml"
PINS = Path("products") / R11S / "local-inputs.toml"
ZERO = "0" * 64
CAPS_LINE = b'optional = ["input:keyboard", "input:pointer"]'
S4_CAPS = b'optional = ["input:keyboard", "input:pointer", "compat:t3-microvm"]'
SVC_LINE = b"optional = []\nforbidden = []"
S4_SVC = b'optional = ["berry-vmm"]\nforbidden = []'
VENDOR_FRAGMENT = (TOOLS / "fixtures/vendor-display.toml").read_text(encoding="utf-8")
L1_ONLY = {"required": True, "status": "ABSENT", "sha256": None, "canonical_sha256": None,
           "claim_level": "L1_ASSEMBLABLE", "bringup_stage": 0,
           "board_support_level": "L1_ASSEMBLABLE", "entry_el": "el1", "smmu_enforced": False}


def real(rel: Path) -> bytes:
    return (ROOT / rel).read_bytes()


def swap(data: bytes, edits) -> bytes:
    """逐条字节替换变异；锚串缺席即测试自身出错（防模板漂移后空转）。"""
    for old, new in edits:
        if old not in data:
            raise AssertionError(f"腿锚串缺席：{old!r}")
        data = data.replace(old, new, 1)
    return data


def registry(root: Path, board_bytes: bytes | None = None, recipe_bytes: bytes | None = None) -> Path:
    """临时仓：只读复制 R11s 板表 / 产品清单 / 档位（可带变异字节）。"""
    repo = root / "repo"
    for rel, data in ((BOARD, board_bytes), (RECIPE, recipe_bytes), (Path("profiles/t3.toml"), None)):
        dst = repo / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_bytes(data if data is not None else real(rel))
    return repo


def measured_product() -> bytes:
    """把 R11s 产品的零锚换成实测形摘要（零摘要之外的产品字节不变）。"""
    digest = hashlib.sha256(b"synthetic kernel").hexdigest()
    return swap(real(RECIPE), [(b"KERNEL.ELF@sha256:" + ZERO.encode(), b"KERNEL.ELF@sha256:" + digest.encode())])


def synthetic_lock(bundle: Path, level: str, product: Path, board: dict | None = None,
                   *, alias: Path | None = None, evidence: bool = False):
    """合成一级锁与四份输入（宿主夹具，不是 R11s 的发行记录）。

    board = 板表 [board] 节（缺省取 R11s 真板）。alias 给出时四层指向同一文件，
    冒充四个独立来源。evidence = True 时去掉 blobs 并生成逐阶证据包（L3/L4 的
    静态前置），锁内 firmware / SBOM / 分区摘要按 bundle 现算。
    """
    board = board or tomllib.loads(real(BOARD).decode("utf-8"))["board"]
    spec = release_lock._sample_spec(level)
    spec["build_type"] = "userdebug"
    spec["inputs"]["product"].update(id="berryos-r11s-phone", vendor="berryos",
                                      manifest_sha256=release_lock.sha256_file(product)[0])
    spec["inputs"]["soc"]["id"] = board["soc"]
    for key in ("id", "board_rev", "entry_el", "smmu_enforced", "smmu_disclosure"):
        spec["inputs"]["board"][key] = board[key]
    files: dict[str, Path] = {}
    for kind in ("core", "soc", "board"):
        files[kind] = bundle / f"{kind}.bin"
        if not files[kind].exists():
            files[kind].write_bytes(f"synthetic {kind} input".encode("ascii"))
    files["product"] = product
    for kind, field in (("core", "artifact_sha256"), ("soc", "artifact_sha256"),
                        ("board", "artifact_sha256"), ("product", "manifest_sha256")):
        spec["inputs"][kind]["repo"] = f"https://git.example.org/berry/{kind}.git"
        spec["inputs"][kind][field] = release_lock.sha256_file(alias or files[kind])[0]
    if alias:
        files = dict.fromkeys(files, alias)
    if evidence:
        spec.pop("blobs")  # 带 Vendor HAL 的 L4 由 release_lock 的 SMMU 门先拒；这里只验其余门
        write_assets(bundle, {**spec, "blobs": []})
        fixture(bundle, {**spec, "blobs": []})
        lock, rendered = release_lock.generate_lock(spec, root_dir=bundle)
    else:
        lock, rendered = release_lock.generate_lock(spec)
    path = bundle / "release.lock.toml"
    path.write_text(rendered, encoding="utf-8")
    return path, {kind: str(value) for kind, value in files.items()}, lock


class Harness:
    def __init__(self, name: str):
        self.name, self.legs, self.fails = name, 0, []

    def ok(self, label: str, cond: bool, detail: str = "") -> None:
        self.legs += 1
        if cond:
            print(f"  r11s-admission 过（{self.name}）: {label}")
        else:
            self.fails.append(label)
            suffix = f"（{detail}）" if detail else ""
            verdict = "翻红（预期）" if self.name.startswith("拆 ") else "FAIL"
            print(f"  r11s-admission {verdict}（{self.name}）: {label}{suffix}",
                  file=sys.stdout if verdict != "FAIL" else sys.stderr)

    def reject(self, label: str, needles, fn) -> None:
        try:
            with contextlib.redirect_stdout(io.StringIO()):
                fn()
        except (assemble.Reject, ValueError, OSError) as exc:
            self._verdict(label, needles, str(exc))
        else:
            self.ok(label, False, "被门禁放行")

    def reject_list(self, label: str, needles, errors) -> None:
        """板表 / 锁校验器返回错误列表而不抛异常——空列表即放行。"""
        self._verdict(label, needles, "; ".join(errors))

    def _verdict(self, label: str, needles, text: str) -> None:
        missing = [needle for needle in needles if needle not in text]
        self.ok(label, bool(text) and not missing,
                f"文案缺 {missing}：{text}" if text else "错误列表为空")


def plan_of(repo: Path, out: Path, **kw) -> dict:
    with contextlib.redirect_stdout(io.StringIO()):
        path = assemble.do_product(R11S, str(out), str(repo), **kw)
    return json.loads(Path(path).read_text(encoding="utf-8"))


def cli(args: list[str], cwd: Path) -> subprocess.CompletedProcess:
    env = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1"}
    return subprocess.run([sys.executable, "-B", *args], cwd=cwd, env=env,
                          text=True, capture_output=True, timeout=120)


# ---------------------------------------------------------------- 五面
def face_r11s_stays_l1(h: Harness, td: Path) -> None:
    one, two = td / "plan-a", td / "plan-b"
    first = plan_of(ROOT, one)["release_lock"]
    second = plan_of(ROOT, two)["release_lock"]
    h.ok("真仓 R11s 计划携 release_lock 段：真机板、ABSENT、L1、阶段 0、无锁摘要", first == L1_ONLY, str(first))
    h.ok("R11s 计划确定性（两次字节相同）",
         (one / "resolved-plan.json").read_bytes() == (two / "resolved-plan.json").read_bytes())
    board = tomllib.loads(real(BOARD).decode("utf-8"))
    product = assemble.load_product(str(ROOT / RECIPE), strict=True)
    h.ok("R11s 真板 × 真产品过装配准入（EL1 板的原生能力、零锚只作 L1 占位）",
         board_check.check_assembly_admission(board, product) == [])
    h.ok("R11s 板 × 产品 × 本地指纹过 L1 声明口",
         board_check.check_local_inputs(ROOT / BOARD, ROOT / RECIPE, ROOT / PINS) == [])
    stray = [str(p) for pattern in ("products/**/release.lock.toml", "boards/**/release.lock.toml",
                                    "tools/boards/release.lock.toml")
             for p in ROOT.glob(pattern)]
    h.ok("仓内没有 release.lock.toml（不伪造 R11s 锁）", stray == [], str(stray))
    roadmap_lines = (ROOT / "docs/路线图-v1.2.md").read_text(encoding="utf-8").splitlines()
    roadmap = next((l for l in roadmap_lines if l.startswith("| P1 → P2 · SDM660+ |")), "")
    h.ok("路线图 SDM660+ 行仍写 R11s 仅 L1", "R11s 仅 L1" in roadmap, roadmap[:80])
    # 实产定稿门：无锁真机板计划只是 L1 声明。
    packed = td / "packed.manifest.txt"
    packed.write_text("item path=/KERNEL.ELF sha256=" + "b" * 64 + " size=000000123\n", encoding="ascii")
    h.reject("无锁真机板计划不得定稿为镜像计划", ["release.lock"],
             lambda: assemble.finalize_packed_plan(one / "resolved-plan.json", packed))
    stale = td / "stale-plan.json"
    stale.write_text('{"product": {}}\n', encoding="utf-8")
    h.reject("缺 release_lock 段的旧计划不得定稿", ["缺 release_lock 段"],
             lambda: assemble.finalize_packed_plan(stale, packed))
    # 真机板自报更高等级却拿不出锁（产品换实测形锚，排除零锚门先咬）。
    upgraded = swap(real(BOARD), [(b'\nsupport_level = "L1_ASSEMBLABLE"\n', b'\nsupport_level = "L2_SIM_BOOTED"\n')])
    repo = registry(td / "unlocked", upgraded, measured_product())
    h.reject("真机板自报 L2 却拿不出发行锁", ["L1_ASSEMBLABLE"], lambda: plan_of(repo, td / "unlocked-out"))
    h.reject("带锁却缺四份显式输入", ["显式 --input-file"],
             lambda: plan_of(repo, td / "noinput", release_lock=str(td / "none.lock.toml")))
    h.reject("无锁却带 --input-file", ["仅随 --release-lock"],
             lambda: plan_of(repo, td / "orphan", input_files={"core": str(repo / RECIPE)}))
    for pid in ("qemu-virt-rich", "x86-headless"):
        with contextlib.redirect_stdout(io.StringIO()):
            path = assemble.do_product(pid, str(td / f"sim-{pid}"))
        section = json.loads(Path(path).read_text(encoding="utf-8"))["release_lock"]
        h.ok(f"仿真板 {pid} 不要求发行锁、不作发行声明",
             section["required"] is False and section["status"] == "ABSENT"
             and section["claim_level"] is None and section["bringup_stage"] is None, str(section))


def face_el1_rejects_s4(h: Harness, td: Path) -> None:
    cap_product = swap(real(RECIPE), [(CAPS_LINE, S4_CAPS)])
    svc_product = swap(real(RECIPE), [(SVC_LINE, S4_SVC)])
    repo = registry(td / "s4")
    recipe = repo / RECIPE
    pristine = recipe.read_bytes()
    board = ROOT / BOARD
    pins = ROOT / PINS
    for label, data in (("能力 compat:t3-microvm", cap_product), ("服务 berry-vmm", svc_product)):
        needle = "S4" if data is cap_product else "berry-vmm"
        recipe.write_bytes(data)
        h.reject(f"装配器：EL1 板拒 S4 {label}", ["entry_el", needle], lambda: plan_of(repo, td / "s4-out"))
        h.ok(f"EL1 板拒 S4 {label} 时不落计划目录", not (td / "s4-out").exists())
    recipe.write_bytes(pristine)
    # 板 × 锁 × 产品联合口与 --local-inputs 口
    s4_file = td / "s4.toml"
    s4_file.write_bytes(cap_product)
    bundle = td / "l1-lock"
    bundle.mkdir()
    lock, inputs, _ = synthetic_lock(bundle, "L1_ASSEMBLABLE", recipe)
    h.ok("同一把 L1 合成锁配原产品过联合口（对照）",
         board_check.check_file(board, lock, recipe) == [])
    h.reject_list("板 × 锁 × 产品联合口：EL1 板拒 S4 能力", ["S4"],
                  board_check.check_file(board, lock, s4_file))
    h.reject_list("--local-inputs 口：EL1 板拒 S4 能力", ["S4"],
                  board_check.check_local_inputs(board, s4_file, pins))
    # 两个 CLI
    run = cli([str(TOOLS / "board_check.py"), str(board), "--product-manifest", str(s4_file),
               "--local-inputs", str(pins)], ROOT)
    h.ok("board_check CLI 对 EL1 板的 S4 产品退 1 并点名 S4", run.returncode == 1 and "S4" in run.stderr,
         run.stdout + run.stderr)
    recipe.write_bytes(cap_product)
    run = cli([str(TOOLS / "berry_assemble.py"), "--product", R11S, "--out-dir", str(td / "s4-cli")], repo)
    h.ok("berry_assemble CLI 对 EL1 板的 S4 产品退 1 并点名 S4",
         run.returncode == 1 and "S4" in run.stderr and not (td / "s4-cli").exists(), run.stdout + run.stderr)
    recipe.write_bytes(pristine)
    # 带锁正例经 CLI：VERIFIED 且计划携锁摘要 / claim / stage
    lock, inputs, lock_doc = synthetic_lock(bundle, "L1_ASSEMBLABLE", recipe)
    run = cli([str(TOOLS / "berry_assemble.py"), "--product", R11S, "--out-dir", str(td / "locked-cli"),
               "--release-lock", str(lock),
               *[flag for kind, value in inputs.items() for flag in ("--input-file", f"{kind}={value}")]], repo)
    section = json.loads((td / "locked-cli/resolved-plan.json").read_text(encoding="utf-8"))["release_lock"]
    h.ok("CLI 带锁与四份显式输入：VERIFIED、锁摘要、canonical、L1、阶段 0",
         run.returncode == 0 and section == {
             **L1_ONLY, "status": "VERIFIED",
             "sha256": release_lock.sha256_file(lock)[0],
             "canonical_sha256": lock_doc["supply_chain"]["canonical_sha256"]},
         run.stdout + run.stderr + str(section))
    dup = cli([str(TOOLS / "berry_assemble.py"), "--product", R11S, "--release-lock", str(lock),
               "--input-file", "core=a", "--input-file", "core=b"], repo)
    h.ok("CLI 重复 --input-file 层退 2（用法错）", dup.returncode == 2 and "core=b" in dup.stderr, dup.stderr)


def face_d7_rejects_l4(h: Harness, td: Path) -> None:
    l4 = release_lock._sample_spec("L4_SUPPORTED")
    l4["inputs"]["board"].update(smmu_enforced=False, smmu_disclosure="ADR-82-D7: no SMMU")
    errs = release_lock.verify_lock(l4)
    h.ok("锁层：带 Vendor HAL 的 L4 无 SMMU 拒", any("smmu_enforced" in e for e in errs), str(errs))
    # 板 × 锁门（纯函数）：合成桥板无 SMMU、逐槽 D7 披露
    qemu_text = (TOOLS / "boards/qemu-virt.toml").read_text(encoding="utf-8")
    l4_board_text = re.sub(r'(?m)^support_level = "L2_SIM_BOOTED"', 'support_level = "L4_SUPPORTED"',
                           qemu_text + "\n" + VENDOR_FRAGMENT, count=1)
    l4_board = tomllib.loads(l4_board_text)
    claim = {"verification": {"claim_level": "L4_SUPPORTED"}}
    h.reject_list("板 × 锁门：D7 桥板不得被 L4 绑定", ["D7", "L4"],
                  board_check.check_assembly_admission(l4_board, None, claim))
    h.ok("板 × 锁门：D7 桥板可记 L2",
         board_check.check_assembly_admission(l4_board, None, {"verification": {"claim_level": "L2_SIM_BOOTED"}}) == [])
    guarded = copy.deepcopy(l4_board)
    guarded["board"]["smmu_enforced"] = True
    h.ok("板 × 锁门：已启用 SMMU 的桥板不以 D7 拒",
         board_check.check_assembly_admission(guarded, None, claim) == [])
    # 板 × 锁联合口端到端（L4 证据包齐全也只是静态对拍）
    bundle = td / "d7-l4"
    bundle.mkdir()
    qemu_board = tomllib.loads(qemu_text)["board"]
    spec = release_lock._sample_spec("L4_SUPPORTED")
    spec.pop("blobs")
    for key in ("id", "board_rev", "entry_el", "smmu_enforced", "smmu_disclosure"):
        spec["inputs"]["board"][key] = qemu_board[key]
    spec["inputs"]["soc"]["id"] = qemu_board["soc"]
    write_assets(bundle, {**spec, "blobs": []})
    fixture(bundle, {**spec, "blobs": []})
    lock, _ = release_lock.generate_lock(spec, root_dir=bundle)
    lock_path = bundle / "release.lock.toml"
    lock_path.write_text(_, encoding="utf-8")
    board_file = bundle / "d7-board.toml"
    board_file.write_text(l4_board_text, encoding="utf-8")
    errs = board_check.check_file(board_file, lock_path)
    h.ok("板 × 锁联合口：D7 桥板拒 L4 锁", len(errs) == 1 and "D7" in errs[0] and "L4" in errs[0], str(errs))
    # 装配器有锁路径：R11s 真机板加桥、自报 L4、产品用实测形锚、L4 锁与证据包齐全
    product = measured_product()
    bridge = swap(real(BOARD), [
        (b'\nsupport_level = "L1_ASSEMBLABLE"\n', b'\nsupport_level = "L4_SUPPORTED"\n')])
    bridge += b"\n" + VENDOR_FRAGMENT.encode("utf-8")
    repo = registry(td / "bridge", bridge, product)
    bundle = td / "r11s-l4"
    bundle.mkdir()
    r11s_board = tomllib.loads(real(BOARD).decode("utf-8"))["board"]
    lock, inputs, lock_doc = synthetic_lock(
        bundle, "L4_SUPPORTED", repo / RECIPE, r11s_board, evidence=True)
    fw = lock_doc["firmware"][0]
    (repo / BOARD).write_bytes(swap(bridge, [
        (b'sha256 = "' + ZERO.encode() + b'"', b'sha256 = "' + fw["sha256"].encode() + b'"'),
        (b"\nsize = 0\n", f"\nsize = {fw['size']}\n".encode())]))
    h.reject("装配器有锁路径：D7 桥板 × L4 锁拒", ["D7", "L4"],
             lambda: plan_of(repo, td / "bridge-out", release_lock=str(lock), input_files=inputs))
    h.ok("D7 × L4 被拒时不落计划目录", not (td / "bridge-out").exists())


def face_zero_hash_only_l1(h: Harness, td: Path) -> None:
    for level in ("L2_SIM_BOOTED", "L3_HW_INSTALLED", "L4_SUPPORTED"):
        for where, mutate in (("Core 输入", lambda s: s["inputs"]["core"].update(artifact_sha256=ZERO)),
                              ("PIL 固件", lambda s: s["firmware"][0].update(sha256=ZERO)),
                              ("Vendor HAL blob", lambda s: s["blobs"][0].update(sha256=ZERO))):
            spec = release_lock._sample_spec(level)
            mutate(spec)
            errs = release_lock.verify_lock(spec)
            h.ok(f"锁层：{level} 的 {where}零摘要拒", any("禁止全零" in e for e in errs), str(errs))
    l1 = release_lock._sample_spec("L1_ASSEMBLABLE")
    l1["firmware"][0].update(sha256=ZERO, size=0)
    errs = release_lock.verify_lock(l1)
    h.ok("锁层：L1 阶段 0 允许固件零摘要占位", not any("禁止全零" in e for e in errs), str(errs))
    # 板表披露：非 L1 板拒零摘要；L1 板放行
    placeholder = {"path": "blobs/placeholder.so", "license": "test", "origin": "fixture",
                   "usage": "placeholder", "sha256": ZERO, "size": 0}
    qemu = tomllib.loads((TOOLS / "boards/qemu-virt.toml").read_text(encoding="utf-8"))
    qemu["blobs"] = [dict(placeholder)]
    errs = board_check.validate_board_data(qemu)
    h.ok("板表：L2 板拒零摘要 blob 占位", any("仅 L1" in e for e in errs), str(errs))
    r11s = tomllib.loads(real(BOARD).decode("utf-8"))
    r11s["blobs"] = [dict(placeholder)]
    h.ok("板表：L1 板允许零摘要占位", not any("仅 L1" in e for e in board_check.validate_board_data(r11s)))
    # 装配器：真机板零锚 × 经验证的 L3 锁拒；实测形锚配同一流程才记 VERIFIED / L3
    upgraded = swap(real(BOARD), [(b'\nsupport_level = "L1_ASSEMBLABLE"\n', b'\nsupport_level = "L3_HW_INSTALLED"\n')])
    product = measured_product()
    repo = registry(td / "l3", upgraded, product)
    bundle = td / "r11s-l3"
    bundle.mkdir()
    r11s_board = tomllib.loads(upgraded.decode("utf-8"))["board"]
    lock, inputs, lock_doc = synthetic_lock(
        bundle, "L3_HW_INSTALLED", repo / RECIPE, r11s_board, evidence=True)
    fw = lock_doc["firmware"][0]
    measured_board = swap(upgraded, [
        (b'sha256 = "' + ZERO.encode() + b'"', b'sha256 = "' + fw["sha256"].encode() + b'"'),
        (b"\nsize = 0\n", f"\nsize = {fw['size']}\n".encode())])
    (repo / BOARD).write_bytes(measured_board)
    section = plan_of(repo, td / "l3-measured", release_lock=str(lock), input_files=inputs)["release_lock"]
    h.ok("实测形锚 × 经验证的 L3 锁：VERIFIED、L3、阶段 3、携锁摘要",
         section == {**L1_ONLY, "status": "VERIFIED", "sha256": release_lock.sha256_file(lock)[0],
                     "canonical_sha256": lock_doc["supply_chain"]["canonical_sha256"],
                     "claim_level": "L3_HW_INSTALLED", "bringup_stage": 3,
                     "board_support_level": "L3_HW_INSTALLED"}, str(section))
    zero_repo = registry(td / "l3-zero", measured_board, real(RECIPE))  # 原产品的零锚
    bundle = td / "r11s-l3-zero"
    bundle.mkdir()
    lock, inputs, _ = synthetic_lock(bundle, "L3_HW_INSTALLED", zero_repo / RECIPE, r11s_board, evidence=True)
    h.reject("装配器：真机板零锚 × 经验证的 L3 锁拒", ["L1 占位", "L3_HW_INSTALLED"],
             lambda: plan_of(zero_repo, td / "l3-zero-out", release_lock=str(lock), input_files=inputs))
    # 无锁真机板自报 L3 + 零锚：零锚门先咬
    zero_repo2 = registry(td / "l3-unlocked", upgraded, real(RECIPE))
    h.reject("装配器：真机板零锚 × 自报 L3 且无锁", ["L1 占位"], lambda: plan_of(zero_repo2, td / "l3-unlocked-out"))
    # 对照：仿真板的占位锚不触零摘要门
    h.ok("仿真板占位锚不受零摘要门限",
         board_check.check_assembly_admission(qemu, assemble.load_product(
             str(ROOT / "products/qemu-virt-rich/product.toml"), strict=True)) == [])


def face_same_file(h: Harness, td: Path) -> None:
    repo = registry(td / "alias")
    recipe = repo / RECIPE
    bundle = td / "alias-lock"
    bundle.mkdir()
    lock, inputs, _ = synthetic_lock(bundle, "L1_ASSEMBLABLE", recipe, alias=recipe)
    errs = release_lock.admit_lock_file(lock, dict.fromkeys(inputs, recipe))
    h.ok("admit_lock_file：一份文件冒充四层，三层别名皆点名",
         len(errs) == 3 and all("同一文件" in e for e in errs), str(errs))
    partial = release_lock.admit_lock_file(lock, {"core": inputs["core"]})
    h.ok("admit_lock_file：缺层即拒", bool(partial) and "显式输入" in partial[0], str(partial))
    h.reject("装配器：四层同一文件冒充独立来源拒", ["同一文件"],
             lambda: plan_of(repo, td / "alias-out", release_lock=str(lock), input_files=inputs))
    h.ok("同文件四层被拒时不落计划目录", not (td / "alias-out").exists())
    distinct = td / "distinct-lock"
    distinct.mkdir()
    lock, inputs, _ = synthetic_lock(distinct, "L1_ASSEMBLABLE", recipe)
    h.ok("admit_lock_file：四份互异实物过（对照）", release_lock.admit_lock_file(lock, {k: Path(v) for k, v in inputs.items()}) == [])


FACES = (face_r11s_stays_l1, face_el1_rejects_s4, face_d7_rejects_l4,
         face_zero_hash_only_l1, face_same_file)


def run_faces(h: Harness) -> None:
    with tempfile.TemporaryDirectory(prefix="berry-r11s-admission-") as td:
        for face in FACES:
            face(h, Path(td))


def self_test() -> int:
    """拆门突变：逐个把门换成恒放行，对应面必须翻红；全部还原后再跑一遍基线。"""
    baseline = Harness("基线")
    run_faces(baseline)
    weak_l1 = lambda doc, paths: release_lock.verify_input_files(doc, paths)  # noqa: E731
    mutations = (
        ("EL1 × S4 门", release_lock, "check_entry_el_admission", lambda *a, **k: [], face_el1_rejects_s4),
        ("D7 × L4 门", board_check, "_d7_l4_error", lambda *a, **k: None, face_d7_rejects_l4),
        ("零锚仅 L1 门", board_check, "_zero_anchor_error", lambda *a, **k: None, face_zero_hash_only_l1),
        ("同文件四层门", release_lock, "verify_l1_machine_inputs", weak_l1, face_same_file),
        ("四输入齐备门", release_lock, "admit_lock_file", lambda path, files: release_lock.verify_lock_file(path), face_same_file),
        ("无锁真机板钉 L1", assemble, "_declaration_only", lambda section, board: section, face_r11s_stays_l1),
        ("实产定稿门", assemble, "_require_verified_release", lambda section: None, face_r11s_stays_l1),
    )
    bitten = 0
    for label, module, name, dummy, face in mutations:
        original = getattr(module, name)
        probe = Harness(f"拆 {label}")
        try:
            setattr(module, name, dummy)
            with tempfile.TemporaryDirectory(prefix="berry-r11s-mutation-") as td:
                face(probe, Path(td))
        finally:
            setattr(module, name, original)
        if probe.fails:
            bitten += 1
            print(f"  r11s-admission 突变被咬（{label}）: {probe.fails[0]}")
        else:
            print(f"  r11s-admission 突变漏网（{label}）: 拆门后该面仍全绿", file=sys.stderr)
            baseline.fails.append(f"突变漏网：{label}")
    again = Harness("还原后")
    run_faces(again)
    total = baseline.legs + again.legs + sum(1 for _ in mutations)
    failed = len(baseline.fails) + len(again.fails) + (len(mutations) - bitten)
    print(f"r11s-admission self-test: {'PASS' if not failed else 'FAIL'}"
          f"（{len(mutations)} 处拆门全被咬，{total} 腿）")
    return 1 if failed else 0


def main(argv: list[str]) -> int:
    if len(argv) == 2 and argv[1] == "--self-test":
        return self_test()
    if argv[1:] != []:
        print(__doc__.splitlines()[0] + "\n用法: test-r11s-admission.py [--self-test]", file=sys.stderr)
        return 2
    h = Harness("五面")
    run_faces(h)
    print(f"r11s-admission: {'PASS' if not h.fails else 'FAIL'}（{h.legs} 腿；"
          "合成夹具只证静态准入，R11s 仍 L1_ASSEMBLABLE，实机 / 四源真实性 NOT_PROVEN）")
    return 1 if h.fails else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
