"""Offline four-boot receipt tests. Only in-memory data and temporary files."""
import json
from pathlib import Path
import runpy
import tempfile
import unittest


M = runpy.run_path(str(Path(__file__).with_name("smoke-bsh-start.py")))
VERIFY = M["verify"]
H = M["digest"]
COMMIT = "e" * 40


class ReceiptTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        for i, (name, expected) in enumerate(M["CASES"].items()):
            log = b"\n".join((*M["PREFIX"], *expected, b""))
            self.path(name, ".log").write_bytes(log)
            labels = M["CORE"] if i < 2 else M["CORE"] + M["CHANNEL"]
            symbols = {s: 0x220000 + 16 * j for j, s in enumerate(labels)}
            # Independent expectations, not the production path generator.
            order = [[0, 1, 2, 3], [], [0, 1, 2, 6, 3], [0, 4, 5, 5, 1, 2, 6, 6, 3]][i]
            self.write(name, dict(schema=M["SCHEMA"], case=name, commit=COMMIT,
                                  run="1" * 64, kernel="aabc"[i] * 64, efi="d" * 64,
                                  elf="abcc"[i] * 64, disk=str(i) * 64, log=H(log),
                                  symbols=symbols, executed=[symbols[labels[j]] for j in order]))
        self.pin = VERIFY(self.root, COMMIT, None)["sha256"]

    def path(self, name, ext=".json"):
        return self.root / (name + ext)

    def write(self, name, item):
        self.path(name).write_text(json.dumps(item))

    def test_external_pin_and_commit(self):
        report = VERIFY(self.root, COMMIT, self.pin)
        self.assertEqual([v["pcs"] for v in report["cases"].values()], [4, 0, 5, 9])
        for commit, pin in [(COMMIT, "d" * 64), ("0" * 40, self.pin)]:
            with self.assertRaises(ValueError):
                VERIFY(self.root, commit, pin)

    def test_duplicate_keys_and_non_regular_records(self):
        p = self.path("bsh-no-stdin")
        p.write_text('{"case":"bsh-no-stdin",' + p.read_text()[1:])
        with self.assertRaises(ValueError):
            VERIFY(self.root, COMMIT, None)
        p.unlink()
        with self.assertRaises(ValueError):
            VERIFY(self.root, COMMIT, None)
        p.symlink_to(self.path("bsh-mismatch"))
        with self.assertRaises(ValueError):
            VERIFY(self.root, COMMIT, None)

    def test_mixed_capture_denied_even_before_digest_check(self):
        name = "bsh-stdio-output"
        rec = json.loads(self.path(name).read_bytes())
        for key, value in [("run", "f" * 64), ("kernel", "b" * 64), ("efi", "f" * 64),
                           ("elf", "a" * 64), ("disk", "2" * 64), ("case", "bsh-stdio-none")]:
            self.write(name, {**rec, key: value})
            with self.subTest(key=key), self.assertRaises(ValueError):
                VERIFY(self.root, COMMIT, None)

    def test_traces_reject_missing_reordered_extra_and_non_integer(self):
        for name in M["CASES"]:
            rec = json.loads(self.path(name).read_bytes())
            pcs = rec["executed"]
            variants = [pcs + [0x220000]]
            if pcs:
                variants += [pcs[:-1], pcs[::-1], [float(pcs[0]), *pcs[1:]]]
            for bad in variants:
                self.write(name, {**rec, "executed": bad})
                with self.subTest(name=name), self.assertRaises(ValueError):
                    VERIFY(self.root, COMMIT, None)
            self.write(name, rec)

    def test_rehashed_log_still_rejects_wrong_output(self):
        name = "bsh-stdio-output"
        orig = self.path(name, ".log").read_bytes()
        rec = json.loads(self.path(name).read_bytes())
        for data in [orig[:-1], orig + orig, orig.replace(b"exit=1", b"exit=134"),
                     orig.replace(b"X86 bsh output EOF\n", b""), self.path("bsh-stdio-none", ".log").read_bytes()]:
            self.path(name, ".log").write_bytes(data)
            self.write(name, {**rec, "log": H(data)})
            with self.assertRaises(ValueError):
                VERIFY(self.root, COMMIT, None)


if __name__ == "__main__":
    unittest.main()
