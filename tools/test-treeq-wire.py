#!/usr/bin/env python3
"""Host-only tests for smoke-treeq-wire.verify (no build, QEMU, or image start)."""
import runpy
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

SMOKE = Path(__file__).resolve().parent / "smoke-treeq-wire.py"
MODULE = runpy.run_path(str(SMOKE))
VERIFY = MODULE["verify"]

GOOD = (b"eco: tq prod armed\nLAUNCH ok\n"
        b"eco: tq seq=1 tree=1 frame=12 entries=14\n"
        b"eco: tq seq=2 small required=728 unchanged\n"
        b"eco: tq seq=3 tree=2 frame=13 entries=14\n"
        b"berryctl: tree-query done rounds=3 probe=103\n"
        b"eco: tq done\n")


class TreeQueryWireHost(unittest.TestCase):
    def test_receipt(self):
        got = VERIFY(GOOD, Path("synthetic.log"))
        self.assertEqual(got["schema"], "berry.treeq-arm.v1")
        self.assertEqual(got["client"], "berryctl")
        self.assertEqual(got["roundtrips"], 3)
        self.assertEqual(got["route"], "dedicated-stdin-slot+channel+vmo")
        self.assertEqual(got["seq_roundtrips"], 3)
        self.assertEqual(got["entries"], {"tree1": 14, "tree2": 14})
        self.assertTrue(got["capacity_check"]["ok"])
        self.assertTrue(got["production_form"])

    def test_activate(self):
        events = (b"launcher: ta node=4294967295 NoSuchNode\n"
                  b"eco: ta node=4294967295 status=no-such-node\n"
                  b"launcher: ta node=8 NotActivate\n"
                  b"eco: ta node=8 status=not-activate\n"
                  b"launcher: ta node=163 ok\n"
                  b"eco: ta node=163 status=ok\n"
                  b"eco: app CONTACTS it 03\n"
                  b"eco: tq seq=7 tree=3 frame=15 entries=14\n")
        boot = GOOD.replace(b"berryctl:", events + b"berryctl:")
        got = VERIFY(boot, activate=True)
        self.assertEqual(got["node_id"], 163)
        self.assertEqual(got["schema"], "berry.sema2.v1")
        self.assertEqual(got["frames"], [12, 13, 15])
        self.assertEqual(got["roundtrips"], 7)
        self.assertEqual(got["execution_evidence"],
                         {"app": "CONTACTS", "before_frame": 13, "after_frame": 15})
        # A child that already exited legitimately produces the dash form.
        self.assertTrue(VERIFY(boot.replace(b"it 03", b"it --"), activate=True)["activate"])
        for replacement in [b"it ", b"it 0", b"it 03 junk", b"it xx"]:
            with self.subTest(replacement=replacement), self.assertRaises(ValueError):
                VERIFY(boot.replace(b"it 03", replacement), activate=True)
        with self.assertRaises(ValueError):
            VERIFY(boot.replace(b"launcher: ta node=163 ok",
                                b"launcher: ta node=7 ok launcher: ta node=163 ok"), activate=True)
        for old, new in [(b"frame=15", b"frame=13"), (b"CONTACTS", b"other"),
                         (b"node=163 ok", b"node=162 ok"), (b"NotActivate", b"ok"),
                         (b"status=no-such-node", b"status=ok"), (b"seq=7", b"seq=6"),
                         (events, events * 2), (events, b"")]:
            with self.subTest(old=old), self.assertRaises(ValueError):
                VERIFY(boot.replace(old, new), activate=True)
        with self.assertRaises(ValueError):
            VERIFY(GOOD + b"launcher: ta node=163 ok\n")

        for extra in [b"launcher: tadj node=163 ok\n", b"eco: tadj page=0->1\n"]:
            with self.assertRaises(ValueError):
                VERIFY(boot + extra, activate=True)
            with self.assertRaises(ValueError):
                VERIFY(GOOD + extra)

    ADJUST = GOOD.replace(b"berryctl:", b"launcher: tadj node=16909060 Ok\n"
                          b"eco: tadj node=16909060 delta=1 status=ok\n"
                          b"eco: tq seq=5 tree=3 frame=15 entries=10\n"
                          b"eco: tadj page=0->1\nberryctl:")
    PROBE = (ADJUST.replace(b" Ok", b" SignatureRequired").replace(b"status=ok", b"status=signature-required")
             .replace(b"0->1", b"0->0"))

    def test_adjust_roundtrip(self):
        keys = []

        def fake_boot(args, tmp, log, *, signed):
            pk, sig = signed
            self.assertEqual((len(pk), len(sig)), (32, 64))
            node = b"\x04\x03\x02\x01" if keys else bytes(4)
            msg = b"BerryAdjust-v1:\0TA2\x01\x04\0\0\0" + node + b"\x01\0\0\0"
            self.assertEqual((tmp / "adjust.msg").read_bytes(), msg)
            (tmp / "pk.der").write_bytes(bytes.fromhex("302a300506032b6570032100") + pk)
            (tmp / "sig").write_bytes(sig)
            subprocess.check_output(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin",
                                     "-keyform", "DER", "-inkey", "pk.der", "-sigfile", "sig",
                                     "-in", "adjust.msg"], cwd=tmp)
            log.write_bytes(self.ADJUST if keys else self.PROBE)
            keys.append(pk)
            return ["mock"]

        with tempfile.TemporaryDirectory() as td, patch.dict(VERIFY.__globals__, boot=fake_boot):
            args = SimpleNamespace(adjust=True, activate=False)
            got = MODULE["run_adjust"](args, Path(td), Path(td) / "treeq-wire.log")
        self.assertEqual(keys, [keys[0], keys[0]])
        self.assertEqual(got["schema"], "berry.sema2.v3")
        self.assertEqual(got["node_id"], 0x01020304)
        self.assertEqual(got["probe"]["status"], "signature-required")
        self.assertEqual(got["execution_evidence"]["after_page"], 1)
        self.assertEqual(got["roundtrips"], 5)

    def test_adjust_invalid(self):
        for data, node in [(self.PROBE, 0), (self.ADJUST, 16909060)]:
            for old, new in [(b"seq=5", b"seq=7"), (b"frame=15", b"frame=13"),
                             (b"launcher: tadj node=16909060", b"launcher: tadj node=7"),
                             (b"delta=1", b"delta=2"), (b"node=16909060", b"node=0"),
                             (b"page=0->", b"page=1->"), (b"eco: tadj", b"eco: tadj eco: tadj"),
                             (b"berryctl:", b"eco: ta node=1 status=ok\nberryctl:")]:
                with self.subTest(old=old, node=node), self.assertRaises(ValueError):
                    VERIFY(data.replace(old, new), adjust=True, signed_node=node)
        for data, node in [(self.ADJUST, 0), (self.ADJUST, 5), (self.PROBE, 16909060),
                           (self.PROBE.replace(b"0->0", b"0->1"), 0),
                           (self.ADJUST.replace(b"0->1", b"0->0"), 16909060)]:
            with self.assertRaises(ValueError):
                VERIFY(data, adjust=True, signed_node=node)

    def test_action_cannot_hide_in_query_prefix(self):
        for action in [b"launcher: ta node=163 ok", b"eco: ta node=163 status=ok"]:
            with self.subTest(action=action), self.assertRaises(ValueError):
                VERIFY(GOOD.replace(b"eco: tq done", action + b"eco: tq done"))

    def test_mutations_rejected(self):
        mutations = {
            "missing client": GOOD.replace(b"berryctl: tree-query done rounds=3 probe=103\n", b""),
            "duplicate client": GOOD + b"berryctl: tree-query done rounds=3 probe=103\n",
            "wrong entry count": GOOD.replace(b"entries=14", b"entries=13"),
            "wrong probe capacity": GOOD.replace(b"probe=103", b"probe=1"),
            "late client": GOOD.replace(b"berryctl: tree-query done rounds=3 probe=103\n", b"") + b"berryctl: tree-query done rounds=3 probe=103\n",
            "launch missing": GOOD.replace(b"LAUNCH ok\n", b"", 1),
            "old launch form": GOOD.replace(b"LAUNCH ok", b"LAUNCH v=7", 1),
            "armed after launch": GOOD.replace(b"eco: tq prod armed\nLAUNCH", b"LAUNCH", 1) + b"eco: tq prod armed\n",
            "seq1 before launch": GOOD.replace(b"LAUNCH ok\n", b"LAUNCH ok\n", 1).replace(
                b"eco: tq prod armed\nLAUNCH ok\n", b"eco: tq prod armed\n", 1) + b"LAUNCH ok\n",
            "seq1 missing": GOOD.replace(b"eco: tq seq=1 tree=1 frame=12 entries=14\n", b"", 1),
            "unknown seq": GOOD.replace(b"seq=3 tree=2 frame=13 entries=14", b"seq=4 tree=2 frame=13 entries=14", 1),
            "seq order": GOOD.replace(b"seq=1 tree=1 frame=12 entries=14", b"seq=3 tree=2 frame=12 entries=14", 1),
            "frame zero": GOOD.replace(b"frame=12", b"frame=0", 1),
            "stale frame": GOOD.replace(b"frame=13", b"frame=12"),
            "unrelated early fault": b"EXCEPTION\n" + GOOD,
            "trailing junk": GOOD.replace(b"entries=14", b"entries=14 junk"),
            "frame backwards": GOOD.replace(b"frame=13", b"frame=11", 1),
            "entries zero": GOOD.replace(b"entries=14", b"entries=0", 1),
            "entries over cap": GOOD.replace(b"entries=14", b"entries=41", 1),
            "capacity drift": GOOD.replace(b"required=728", b"required=729", 1),
            "done missing": GOOD.replace(b"eco: tq done\n", b"", 1),
            "tq error": GOOD + b"eco: tq error\n",
            "exception": GOOD + b"EXCEPTION tree query\n",
            "forbidden SEMTREE": GOOD + b"launcher: SEMTREE 1 deadbeef\n",
        }
        for name, sample in mutations.items():
            with self.subTest(name=name), self.assertRaises(ValueError):
                VERIFY(sample, Path("synthetic.log"))

    def test_early_kernel_probe_and_serial_prefix(self):
        data = b"=== EXCEPTION ===\nG1.5: kill user task 'user_rogue_ptr'\n" + GOOD.replace(b"eco:", b"bsh> AAAveco:")
        self.assertTrue(VERIFY(data)["capacity_check"]["ok"])
        with self.assertRaises(ValueError):
            VERIFY(data + b"EXCEPTION\n")

    def test_unrelated_error_text_is_ignored(self):
        self.assertEqual(VERIFY(GOOD + b"ordinary error text\n")["seq_roundtrips"], 3)

        sample = GOOD.replace(b"frame=12", b"frame=999", 1).replace(b"frame=13", b"frame=1000", 1)
        self.assertEqual(VERIFY(sample)["entries"]["tree1"], 14)


if __name__ == "__main__":
    unittest.main()
