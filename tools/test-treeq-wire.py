#!/usr/bin/env python3
"""Host-only tests for smoke-treeq-wire.verify (no build, QEMU, or image start)."""
import runpy
import struct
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
    def test_swipe_golden_is_a_separate_signed_desktop_grant(self):
        args = SimpleNamespace(swipe=True, adjust=False, activate=False)
        key = subprocess.check_output(["openssl", "genpkey", "-algorithm", "ED25519"])
        with tempfile.TemporaryDirectory() as td:
            d = Path(td)
            signed = MODULE["signed_swipe"](d, key, 21, 4, b"\xab" * 32)
            pk, wire = signed
            raw = b"TS\x01\0" + struct.pack("<IIQ", 4, 21, 4) + b"\xab" * 32 + bytes([7, 1, 88, 2, 120, 0, 0, 0])
            self.assertEqual(wire[:60], raw)
            self.assertEqual((d / "swipe.msg").read_bytes(), b"BerrySwipe-v1:\0" + raw)
            self.assertEqual(MODULE["fixture_files"](args, signed), {
                "tree-query": b"1", "tree-activate": b"2", "trust-pk": pk,
                "tree-swipe": wire, "product-form": b"desktop",
            })
            for bad in [wire[:-1], wire + b"\0", wire[60:]]:
                with self.assertRaises(ValueError):
                    MODULE["fixture_files"](args, (pk, bad))
            tampered = MODULE["signed_swipe"](d, key, 21, 4, b"\xab" * 32, tamper=True)[1]
            self.assertEqual(tampered[:60], raw)
            self.assertNotEqual(tampered[60:], wire[60:])
        for marker in [b"launcher: ts node=21 Ok vx=-1234", b"eco: ts frame=4"]:
            with self.assertRaises(ValueError):
                VERIFY(GOOD + marker + b"\n")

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
                  b"eco: tq seq=7 tree=3 frame=15 entries=14\n"
                  b"berryctl: focus skipped: activation changed foreground\n")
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
                         (b"focus skipped", b"focus sent"),
                         (b"activation changed foreground", b"unexpected skip"),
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

    TE_EVENTS = (b"launcher: tte mode=2 node=8 Ok\n"
                 b"eco: tte node=8 status=ok\n"
                 b"eco: tq seq=5 tree=3 frame=15 entries=14\n"
                 b"eco: tte clock=8 p0=changed-exact bytes=5->6\n")
    TE = GOOD.replace(b"berryctl:", TE_EVENTS + b"berryctl:")
    DENIED = (TE.replace(b" Ok", b" SignatureRequired").replace(b"status=ok", b"status=signature-required")
              .replace(b"changed-exact bytes=5->6", b"unchanged bytes=5->5"))
    MODE1 = DENIED.replace(b"mode=2", b"mode=1")

    def test_text_edit_four_boot_contract(self):
        runs = []
        images = []

        def fake_boot(args, tmp, log, *, signed):
            case = args.text_case
            self.assertFalse(any(p.exists() for p in images))
            images.append(tmp)
            if case is None:
                self.assertIsNone(signed)
            else:
                pk, sig = signed
                self.assertEqual((len(pk), len(sig)), (32, 64))
                node = 0 if case == "tampered" else 8
                golden = b"BerryTextEdit-v1:\0TE\x01\0\x04\0\0\0" + bytes([node]) + b"\0\0\0\x06\0TE-42!"
                self.assertEqual((tmp.parent / "clock.msg").read_bytes(), golden)
                (tmp / "public.der").write_bytes(bytes.fromhex("302a300506032b6570032100") + pk)
                (tmp / "sig").write_bytes(sig)
                subprocess.check_output(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin",
                                         "-keyform", "DER", "-inkey", "public.der", "-sigfile", "sig",
                                         "-in", "../clock.msg"], cwd=tmp)
            log.write_bytes({None: GOOD, "tampered": self.DENIED, "mode1": self.MODE1, "signed": self.TE}[case])
            runs.append((case, signed))
            return ["mock"]

        with tempfile.TemporaryDirectory() as td, patch.dict(VERIFY.__globals__, boot=fake_boot):
            args = SimpleNamespace(adjust=False, activate=False, text_edit=True)
            result = MODULE["run_text_edit"](args, Path(td), Path(td) / "treeq-wire.log")
            self.assertFalse(any(p.exists() for p in images))
        self.assertEqual([name for name, _ in runs], [None, "tampered", "mode1", "signed"])
        self.assertEqual(runs[1][1][0], runs[3][1][0])
        self.assertEqual(runs[2][1], runs[3][1])
        self.assertEqual(result["schema"], "berry.sema2-te.v2")
        self.assertEqual(result["execution_evidence"]["readback"], "changed-exact")
        self.assertEqual(result["frames"], [12, 13, 15])
        self.assertTrue(result["guest_dispatch"])
        for case in ["tampered", "mode1"]:
            self.assertEqual(result["probes"][case]["status"], "signature-required")
            self.assertFalse(result["probes"][case]["guest_dispatch"])

    def test_text_edit_mutations(self):
        for case, sample, node in [("signed", self.TE, 8), ("mode1", self.MODE1, 8), ("tampered", self.DENIED, 0)]:
            options = dict(text_case=case, signed_node=node)
            VERIFY(sample, **options)
            for old, new in [(b"node=8 status=", b"node=6 status="), (b"clock=8", b"clock=9"),
                             (b"seq=5", b"seq=7"), (b"frame=15", b"frame=13"),
                             (b"mode=", b"mode=9"), (b"status=", b"status=x"),
                             (b"p0=", b"p0=unknown"), (b"bytes=5->", b"bytes=5->9"),
                             (b"launcher: tte", b"launcher: tte launcher: tte"),
                             (b"berryctl:", b"eco: ta node=163 status=ok\nberryctl:"),
                             (b"berryctl:", b"eco: tf node=8 status=ok\nberryctl:"),
                             (b"berryctl:", b"eco: tadj node=21 delta=1 status=ok\nberryctl:")]:
                self.assertIn(old, sample)
                with self.subTest(case=case, old=old), self.assertRaises(ValueError):
                    VERIFY(sample.replace(old, new), **options)
            for bad in [sample + b"TE-42!\n", sample.replace(b"eco: tte clock=", b"missing clock="),
                        sample.replace(b"eco: tq done", b"launcher: tte node=8 Okeco: tq done")]:
                with self.assertRaises(ValueError):
                    VERIFY(bad, **options)
            with self.assertRaises(ValueError):
                VERIFY(sample, text_case=case, signed_node=node + 1)
        for other in [GOOD, self.ADJUST]:
            with self.assertRaises(ValueError):
                VERIFY(other + self.TE_EVENTS[:self.TE_EVENTS.index(b"\n")],
                       adjust=other == self.ADJUST, signed_node=16909060)
        with self.assertRaises(ValueError):
            VERIFY(self.MODE1, text_case="tampered", signed_node=0)
        with self.assertRaises(ValueError):
            VERIFY(self.DENIED, text_case="signed", signed_node=8)
        with self.assertRaises(ValueError):
            VERIFY(self.TE, text_case="signed", signed_node=8, activate=True)

    INPUT_EMPTY = b"launcher: input verified node=8 bytes=0 focused=1\n"
    INPUT_FULL = b"launcher: input verified node=8 bytes=6 focused=1\n"
    SEARCH = (TE.replace(b"clock=8", b"input=8").replace(b"bytes=5->", b"bytes=0->")
              .replace(b"entries=14", b"entries=9").replace(b"required=728", b"required=468")
              .replace(b"launcher: tte", INPUT_EMPTY * 2 + b"launcher: tte")
              .replace(b"eco: tq seq=5", INPUT_FULL + b"eco: tq seq=5"))
    SEARCH_DENIED = (SEARCH.replace(b" Ok", b" SignatureRequired").replace(b"status=ok", b"status=signature-required")
                     .replace(b"changed-exact bytes=0->6", b"unchanged bytes=0->0").replace(INPUT_FULL, INPUT_EMPTY))

    def test_search_probe_and_signed(self):
        runs = []

        def fake_boot(args, tmp, log, *, signed):
            pk, sig = signed
            probe = args.text_case == "tampered"
            self.assertEqual(MODULE["fixture_files"](args, signed), {
                "tree-query": b"1", "tree-search": b"1", "tree-activate": b"2",
                "tree-text-edit.txt": b"TE-42!", "tree-text-edit.sig": sig, "trust-pk": pk})
            golden = (b"berry.search.v1\0BerryTextEdit-v1:\0TE\x01\0\x04\0\0\0" +
                      bytes([0 if probe else 8]) + b"\0\0\0\x06\0TE-42!")
            self.assertEqual((tmp.parent / "search.msg").read_bytes(), golden)
            (tmp / "public.der").write_bytes(bytes.fromhex("302a300506032b6570032100") + pk)
            (tmp / "sig").write_bytes(sig)
            subprocess.check_output(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin",
                                     "-keyform", "DER", "-inkey", "public.der", "-sigfile", "sig",
                                     "-in", "../search.msg"], cwd=tmp)
            log.write_bytes(self.SEARCH_DENIED if probe else self.SEARCH)
            runs.append((args.text_case, pk))
            return ["mock"]

        with tempfile.TemporaryDirectory() as td, patch.dict(VERIFY.__globals__, boot=fake_boot):
            args = SimpleNamespace(adjust=False, activate=False, text_edit=True, search_node=0)
            result = MODULE["run_text_edit"](args, Path(td), Path(td) / "treeq-wire.log")
        self.assertEqual(runs, [("tampered", runs[0][1]), ("signed", runs[0][1])])
        self.assertEqual(result["signed_node"], 8)
        self.assertEqual(result["execution_evidence"]["target"], "search-input")
        self.assertEqual(result["execution_evidence"]["verified_bytes"], 6)
        self.assertEqual(result["probes"]["tampered"]["execution_evidence"]["verified_bytes"], 0)
        self.assertNotIn("mode1_rejected", result["signature_gate"])

    def test_search_mutations(self):
        for case, sample, node in [("signed", self.SEARCH, 8), ("tampered", self.SEARCH_DENIED, 0)]:
            opts = dict(text_case=case, signed_node=node, search_node=8)
            self.assertTrue(VERIFY(sample, **opts)["execution_evidence"]["focused"])
            with self.assertRaises(ValueError):
                VERIFY(sample.replace(b"entries=9", b"entries=10", 1).replace(b"468", b"520"), **opts)
            final = self.INPUT_FULL if node else self.INPUT_EMPTY
            wrong = self.INPUT_EMPTY if node else self.INPUT_FULL
            for old, new in [(b"required=468", b"required=728"), (b"entries=9", b"entries=41"),
                             (b"frame=15 entries=9", b"frame=15 entries=8"), (b"input=8", b"clock=8"),
                             (b"input=8", b"input=9"), (b"bytes=0->", b"bytes=1->"), (b"p0=", b"p1="),
                             (b"focused=1", b"focused=0"), (b"verified node=8", b"verified node=9"),
                             (b"eco: tq done", wrong + b"eco: tq done"), (b"mode=2", b"mode=1"),
                             (final + b"eco: tq seq=5", b"eco: tq seq=5"),
                             (b"0->6" if node else b"0->0", b"0->5")]:
                self.assertIn(old, sample)
                with self.subTest(case=case, old=old), self.assertRaises(ValueError):
                    VERIFY(sample.replace(old, new), **opts)
            with self.assertRaises(ValueError):
                VERIFY(sample.replace(self.INPUT_EMPTY, b"").replace(self.INPUT_FULL, b""), **opts)
            with self.assertRaises(ValueError):
                VERIFY(sample, text_case=case, signed_node=node, search_node=9)
            with self.assertRaises(ValueError):
                VERIFY(sample, text_case=case, signed_node=node)
        with self.assertRaises(ValueError):
            VERIFY(self.TE + self.INPUT_FULL, text_case="signed", signed_node=8)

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
