#!/usr/bin/env python3
"""Offline receipt + pure-trace checks for tools/smoke-x86-headless-product.py (zero QEMU).

The committed fixture (receipt.json + console.log.hex) is a real OVMF serial boot of the
x86-headless product disk; the serial log is stored hex-encoded because its CRLF line ends
and the trailing space of `bsh> ` are evidence, not whitespace to be trimmed. --verify must
accept the decoded pair and reject log/commit/digest/failure tampering. The execution-trace validator is exercised on synthetic traces: the parent
bookends, seven commands, two spawn windows (one live with the four xhello stubs, one
rejected), and the post-exit new session must all hold.
"""
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "tools/fixtures/x86-headless-product"
LOG = bytes.fromhex((FIXTURE / "console.log.hex").read_text(encoding="utf-8").strip())
ENV = os.environ | {"PYTHONDONTWRITEBYTECODE": "1"}
S = runpy.run_path(str(ROOT / "tools/smoke-x86-headless-product.py"))
B = runpy.run_path(str(ROOT / "tools/smoke-bsh-input.py"))


def symbols():
    names = B["SYMBOLS"]
    base = {k: 0x1000 * (i + 1) for i, k in enumerate(names)}
    base["spawn"] = 0x9000
    for i, name in enumerate(S["CHILD_SYMBOLS"]):
        base["child_" + name] = 0xA000 + 0x100 * i
    return base


def trace(sym, *, live_order=None, child_in_rejected=False, run_line=7, new_session=True):
    """Parent landmarks for `run_line` commands: #1 carries the live spawn window,
    #2 the rejected spawn window, the rest are plain; the last command is exit."""
    entry, interactive, _, line, wait, leave = (sym[k] for k in B["SYMBOLS"])
    spawn = sym["spawn"]
    child = [sym["child_" + n] for n in S["CHILD_SYMBOLS"]]
    order = live_order if live_order is not None else child
    pcs = [entry, interactive, wait, line, spawn, *order, wait, line, spawn]
    if child_in_rejected:
        pcs += [child[0]]
    for _ in range(run_line - 2):
        pcs += [wait, line]
    pcs += [leave]
    if new_session:
        pcs += [entry, interactive, wait]
    return pcs


def materialize(target: Path):
    """Write the decoded evidence pair (exactly what the smoke produced) into `target`."""
    target.mkdir(parents=True)
    (target / "console.log").write_bytes(LOG)
    shutil.copyfile(FIXTURE / "receipt.json", target / "receipt.json")
    return target


class ReceiptTest(unittest.TestCase):
    def setUp(self):
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        self.ev = materialize(tmp / "ev")

    def test_fixture_receipt_verifies(self):
        r = json.loads((self.ev / "receipt.json").read_text(encoding="utf-8"))
        run = subprocess.run([sys.executable, "-B", str(ROOT / "tools/smoke-x86-headless-product.py"), "--verify",
                              str(self.ev), r["commit"]], env=ENV, text=True, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(json.loads(run.stdout)["image"], r["image"][:12])
        self.assertIn(b"\r\n", LOG, "serial CRLF must survive the fixture round-trip")

    def test_receipt_tampering_rejected(self):
        commit = json.loads((self.ev / "receipt.json").read_text(encoding="utf-8"))["commit"]
        cases = {
            "log": lambda d: (d / "console.log").write_bytes((d / "console.log").read_bytes() + b"panic\n"),
            "commit": None,
            "children": lambda d: (d / "receipt.json").write_text(json.dumps(
                {**json.loads((d / "receipt.json").read_text()), "children": {"xhello": "zz"}})),
            "extra": lambda d: (d / "extra.txt").write_text("x"),
        }
        for label, mutate in cases.items():
            with self.subTest(label=label):
                tmp = Path(tempfile.mkdtemp())
                self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
                ev = materialize(tmp / "ev")
                if mutate:
                    mutate(ev)
                run = subprocess.run([sys.executable, "-B", str(ROOT / "tools/smoke-x86-headless-product.py"), "--verify",
                                      str(ev), "0" * 40 if label == "commit" else commit],
                                     env=ENV, text=True, capture_output=True)
                self.assertEqual(run.returncode, 1, label + ": " + run.stdout + run.stderr)
        run = subprocess.run([sys.executable, "-B", str(ROOT / "tools/smoke-x86-headless-product.py"), "--verify",
                              str(self.ev), commit, "--bogus"], env=ENV, text=True, capture_output=True)
        self.assertEqual(run.returncode, 2, "usage error must exit 2")

    def test_exec_session_trace_validator(self):
        sym = symbols()
        ok = S["check_exec_session_path"](B, sym, trace(sym))
        # child_window_pcs counts spawn + the four xhello stubs (receipt field of the real boot: 5).
        self.assertEqual((ok["run_line"], ok["spawn_windows"], ok["child_window_pcs"], ok["new_session_pcs"]), (7, 2, 5, 3))
        # First-appearance order inside the child window is not a contract; _start must lead.
        S["check_exec_session_path"](B, sym, trace(sym, live_order=[sym["child_" + S["CHILD_SYMBOLS"][0]],
                                                          sym["child_" + S["CHILD_SYMBOLS"][3]],
                                                          sym["child_" + S["CHILD_SYMBOLS"][1]],
                                                          sym["child_" + S["CHILD_SYMBOLS"][2]]]))
        bad = {
            "missing stub": trace(sym, live_order=[sym["child_" + S["CHILD_SYMBOLS"][0]]]),
            "start not first": trace(sym, live_order=[sym["child_" + S["CHILD_SYMBOLS"][1]], sym["child_" + S["CHILD_SYMBOLS"][0]]]),
            "child in rejected window": trace(sym, child_in_rejected=True),
            "command drift": trace(sym, run_line=6),
            "no new session": trace(sym, new_session=False),
        }
        for label, pcs in bad.items():
            with self.subTest(label=label):
                with self.assertRaises(ValueError):
                    S["check_exec_session_path"](B, sym, pcs)

    def test_expected_dialogue_matches_fixture_log(self):
        r = json.loads((self.ev / "receipt.json").read_text(encoding="utf-8"))
        self.assertEqual(hashlib.sha256(LOG).hexdigest(), r["log"])
        self.assertEqual(B["body"](LOG), S["expected_dialogue"](B, r["tokens"]))


if __name__ == "__main__":
    unittest.main()
