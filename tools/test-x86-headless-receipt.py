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
    base["spawn_capture"] = 0x9100
    base["capture_read"] = 0x9200
    base["stdin_load"] = 0x9300
    base["ramfs_list"] = 0x9400
    base["ramfs_read"] = 0x9410
    base["ramfs_write"] = 0x9420
    base["ramfs_remove"] = 0x9430
    # Each program links at its own image base: stub addresses never alias.
    for prog, name in enumerate(S["CHILDREN"]):
        for i, stub in enumerate(S["CHILD_SYMBOLS"]):
            base[f"{name}_{stub}"] = 0xA000 + 0x1000 * prog + 0x100 * i
    return base


def identity():
    return S["identity_of"]("0.2.1-beta.15", "x86-uefi-virt", "server-headless")


ARCHIVE = {"berryver": "0123abcd-dirty|level 1|v0.2.1-beta.15",
           "manifest": "true 347072 812920 8129b8 8129c1 8129cc\n"
                       "false 347072 1012920 10129b8 10129c1 10129cc\n"
                       "sysinfo 349552 1812d40 1812dd8 1812de1 1812dec\n"
                       "seq 351056 2012eb0 2012f48 2012f51 2012f5c\n"
           "wc 351064 2812eb0 2812f48 2812f51 2812f5c\n"
           "printenv 351072 3012eb0 3012f48 3012f51 3012f5c\n"}


# Guest RTC = host UTC: the canonical record carries the three `date` readings and
# the host window they must fall into.
CLOCK = {"uptime": ["up 0s", "up 1s"], "sleep_wall_s": 1.0, "date_iso": "2026-12-25T19:04:42Z",
         "date_epoch": "1798225482", "date_gnu": "Fri Dec 25 19:04:42 UTC 2026",
         "host_utc_window": [1798225480.0, 1798225500.0]}


def trace(sym, *, live_order=None, child_in_rejected=False, run_line=88, new_session=True,
          pipe_gaps=True, drains=True, profile=True):
    """Parent landmarks for the 88 run_line calls (87 dialogue commands + the
    startup profile line). Every spawn is a capturing
    spawn (the product shell has no direct stub): live windows open at #3
    sysinfo, #5 true, #7 false, #9 seq, #11 seq, #18 true (Tab), #19 sysinfo
    (Tab), #13 rejected (no drain); #20-32 builtins (clock, archive view);
    #33-35 pipes (capture window A + read [+ stdin_load] + capture window B +
    read); #36-43 RAM files (two more seq windows + ramfs_* transfer pcs);
    #44-46 echo/echo/exit."""
    entry, interactive, _, line, wait, leave = (sym[k] for k in B["SYMBOLS"])
    capture, read, load = sym["spawn_capture"], sym["capture_read"], sym["stdin_load"]
    ram_read, ram_write, ram_list = sym["ramfs_read"], sym["ramfs_write"], sym["ramfs_list"]
    stubs = lambda name: [sym[f"{name}_{n}"] for n in S["CHILD_SYMBOLS"]]
    order = live_order if live_order is not None else stubs(S["RUN_ORDER"][0])
    # Startup profile: run_line's first appearance sits right after interactive
    # (no keyboard wait); it is the +1 in run_line = 50.
    pcs = [entry, interactive] + ([line] if profile else [])
    # uname/echo (#1-2), sysinfo (#3 window + drain), echo (#4) ...
    pcs += [wait, line, wait, line, wait, line, capture, *order] + ([read] if drains else []) + [wait, line]
    # ... true (#5)/echo (#6), false (#7)/echo (#8), seq (#9)/echo (#10), seq (#11)/echo (#12)
    for name in S["RUN_ORDER"][1:5]:
        pcs += [wait, line, capture, *stubs(name)] + ([read] if drains else []) + [wait, line]
    # ... run nosuch (#13, rejected, never drained), echo/type/type/type (#14-17), tr<TAB> (#18) ...
    pcs += [wait, line, capture]
    if child_in_rejected:
        pcs += [child_of(sym)[0]]
    for _ in range(4):
        pcs += [wait, line]
    pcs += [wait, line, capture, *stubs("true"), read]
    # ... sy<TAB> (#19), builtins #20-32 (clock; archive view with ramfs_list/read transfers) ...
    pcs += [wait, line, capture, *stubs("sysinfo"), read]
    # 16 builtins before the pipe block; the command-drift probe shortens only this run.
    for k in range(16 - (88 - run_line)):
        pcs += [wait, line, ram_list, ram_read] if k == 6 else [wait, line]
    # ... pipes #33-35 ...
    for first, second in zip(S["RUN_ORDER"][7:13:2], S["RUN_ORDER"][8:13:2]):
        pcs += [wait, line, capture, *stubs(first), read]
        if pipe_gaps:
            pcs += [load]
        pcs += [capture, *stubs(second), read, read]
    # ... RAM files #36-42: > /n (seq), cat, >> /n (seq), cat, ls /, rm, cat ...
    pcs += [wait, line, capture, *stubs("seq"), read, ram_write]
    pcs += [wait, line, ram_read, ram_read]
    pcs += [wait, line, capture, *stubs("seq"), read, ram_write]
    pcs += [wait, line, ram_read, ram_read]
    pcs += [wait, line, ram_list]
    pcs += [wait, line, sym["ramfs_remove"]]
    pcs += [wait, line, ram_read]
    # ... startup profile evidence #44-46: echo $SHELL, echo $FORM, ls etc ...
    pcs += [wait, line]
    pcs += [wait, line]
    pcs += [wait, line, ram_list]
    # ... in-session scripts #47-50: echo '…' > /s; source /s (pipe inside);
    # echo '…' >> /s; source /s (pipe + echo inside) ...
    pcs += [wait, line, ram_write]
    pcs += [wait, line, ram_read, line, capture, *stubs("seq"), read, load, capture, *stubs("wc"), read, read]
    pcs += [wait, line, ram_read, ram_read, ram_write]
    pcs += [wait, line, ram_read, line, capture, *stubs("seq"), read, load, capture, *stubs("wc"), read, read, line]
    # ... environment message #51-53: printenv; FOO=bar printenv; printenv | wc -l ...
    pcs += [wait, line, capture, *stubs("printenv"), read]
    pcs += [wait, line, capture, *stubs("printenv"), read]
    pcs += [wait, line, capture, *stubs("printenv"), read, load, capture, *stubs("wc"), read, read]
    # ... RAM directories #54-71: mkdir /d, ls /d, seq > /d/f (window), ls, cd, pwd, ls, cat f,
    # echo > g, ls, cd /, rm (not empty), rm g, rm f, rm /d, ls /, mkdir bin (archive), mkdir /a/b ...
    pcs += [wait, line, ram_write]
    pcs += [wait, line, ram_list]
    pcs += [wait, line, capture, *stubs("seq"), read, ram_write]
    for _ in range(15):
        pcs += [wait, line]
    # mkdir bin / mkdir /a/b, then #72-79 the data-disk builtins (blkinfo, blkrd 0,
    # blkwr 7, blkrd 7, two out-of-range probes, two usage errors): plain parent lines.
    for _ in range(2 + 8):
        pcs += [wait, line]
    pcs += [wait, line, leave]
    if new_session:
        pcs += [entry, interactive, line, wait]
    return pcs


def child_of(sym):
    return [sym[f"{n}_{s}"] for n in S["CHILDREN"] for s in S["CHILD_SYMBOLS"]]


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
                {**json.loads((d / "receipt.json").read_text()), "children": {"true": "zz"}})),
            "archive": lambda d: (d / "receipt.json").write_text(json.dumps(
                {**json.loads((d / "receipt.json").read_text()),
                 "archive": {**json.loads((d / "receipt.json").read_text())["archive"], "manifest": "true 1 2 3 4 5\n"}})),
            "clock": lambda d: (d / "receipt.json").write_text(json.dumps(
                {**json.loads((d / "receipt.json").read_text()),
                 "clock": {**json.loads((d / "receipt.json").read_text())["clock"], "sleep_wall_s": 0.01}})),
            "identity": lambda d: (d / "receipt.json").write_text(json.dumps(
                {**json.loads((d / "receipt.json").read_text()),
                 "identity": {**json.loads((d / "receipt.json").read_text())["identity"], "machine": "aarch64"}})),
            "disk": lambda d: (d / "receipt.json").write_text(json.dumps(
                {**json.loads((d / "receipt.json").read_text()),
                 "disk": {**json.loads((d / "receipt.json").read_text())["disk"], "sha256_after": "0" * 64}})),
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
        self.assertEqual(ok["run_line"], 88)
        self.assertEqual(ok["spawn_windows"], 25)
        self.assertEqual(ok["windows"], [["sysinfo", 5], ["true", 5], ["false", 5], ["seq", 5], ["seq", 5],
                                         ["true", 5], ["sysinfo", 5], ["seq", 5], ["wc", 5], ["sysinfo", 5],
                                         ["wc", 5], ["seq", 5], ["wc", 5], ["seq", 5], ["seq", 5], ["seq", 5],
                                         ["wc", 5], ["seq", 5], ["wc", 5], ["printenv", 5], ["printenv", 5],
                                         ["printenv", 5], ["wc", 5], ["seq", 5]])
        # A pipe whose second stage runs before the first was drained and fed
        # is not a pipe: the transfer stubs are part of the contract.
        with self.assertRaises(ValueError):
            S["check_exec_session_path"](B, sym, trace(sym, pipe_gaps=False))
        self.assertEqual(ok["new_session_pcs"], 4)  # entry, interactive, profile line, wait
        # Window order follows the dialogue (sysinfo, true, false, seq, seq, true,
        # sysinfo), not the archive manifest order (true, false, sysinfo, seq): the
        # first-appearance order of TB starts inside a window is not a contract.
        shuffled = [sym[f"sysinfo_{S['CHILD_SYMBOLS'][0]}"], sym[f"sysinfo_{S['CHILD_SYMBOLS'][3]}"],
                    sym[f"sysinfo_{S['CHILD_SYMBOLS'][1]}"], sym[f"sysinfo_{S['CHILD_SYMBOLS'][2]}"]]
        S["check_exec_session_path"](B, sym, trace(sym, live_order=shuffled))
        bad = {
            "sysinfo missing send": trace(sym, live_order=[sym[f"sysinfo_{n}"] for n in S["CHILD_SYMBOLS"][:3]]),
            "foreign program in window": trace(sym, live_order=[sym["sysinfo__start"], *[sym[f"true_{n}"] for n in S["CHILD_SYMBOLS"][1:]]]),
            "start not first": trace(sym, live_order=[sym["sysinfo___berry_x86_channel_recv"], sym["sysinfo__start"],
                                                       sym["sysinfo___berry_x86_channel_send"], sym["sysinfo___berry_x86_process_exit"]]),
            "child in rejected window": trace(sym, child_in_rejected=True),
            "command drift": trace(sym, run_line=87),
            "profile line after a wait": trace(sym, profile=False),
            "undrained window": trace(sym, drains=False),
            "no new session": trace(sym, new_session=False),
        }
        for label, pcs in bad.items():
            with self.subTest(label=label):
                with self.assertRaises(ValueError):
                    S["check_exec_session_path"](B, sym, pcs)

    def test_clock_record_is_bound_to_the_dialogue(self):
        S["check_clocks"](CLOCK)
        text = S["expected_dialogue"](B, ["0123abcd", "89abcdef"], identity(), CLOCK, ARCHIVE)
        self.assertIn(b"bsh> uptime\nup 0s\nbsh> sleep 1\nbsh> uptime\nup 1s\nbsh> ", text)
        self.assertIn(b"bsh> date -I\n2026-12-25T19:04:42Z\nbsh> date +%s\n1798225482\nbsh> "
                      b"date\nFri Dec 25 19:04:42 UTC 2026\nbsh> ", text)
        bad = {
            "equal": {"uptime": ["up 3s", "up 3s"], "sleep_wall_s": 1.0},
            "backwards": {"uptime": ["up 3s", "up 2s"], "sleep_wall_s": 1.0},
            "shape": {"uptime": ["up 3 s", "up 4s"], "sleep_wall_s": 1.0},
            "too fast": {"uptime": ["up 0s", "up 1s"], "sleep_wall_s": 0.1},
            "fields": {"uptime": ["up 0s", "up 1s"]},
            "date outside host window": {**CLOCK, "date_iso": "2026-12-25T18:00:00Z"},
            "date epoch disagrees": {**CLOCK, "date_epoch": "1798000000"},
            "weekday wrong": {**CLOCK, "date_gnu": "Thu Dec 25 19:04:42 UTC 2026"},
        }
        for label, record in bad.items():
            with self.subTest(label=label):
                with self.assertRaises(ValueError):
                    S["check_clocks"](record)

    def test_archive_record_is_bound_to_the_dialogue(self):
        ident = identity()
        archive = dict(ARCHIVE)
        S["check_archive"](archive, ident)
        clocks = CLOCK
        text = S["expected_dialogue"](B, ["0123abcd", "89abcdef"], ident, clocks, archive)
        self.assertIn(b"bsh> ls /\n.berryver\nbin\netc\nbsh> ls bin\nbsh\nfalse\nprintenv\nseq\nsysinfo\ntrue\nwc\nbsh> ", text)
        # Startup banner before the first prompt; the profile's exports are visible.
        self.assertIn(b"X86 bsh pages ready\nBerryOS core-x86_64 \xe2\x80\x94 pure Shell (bsh)\n"
                      b"manifest commands: true false sysinfo seq wc \xc2\xb7 pipes \xc2\xb7 RAM files (reboot-volatile)\nbsh> uname\n", text)
        self.assertIn(b"bsh> echo $SHELL\n/bin/bsh\nbsh> echo $FORM\nserver-headless\nbsh> ls etc\nmotd\nprofile.bsh\n"
                      b"x86-exec.manifest\nbsh> ", text)
        # In-session scripts: a 24-byte line typed in one write (serial ring), echo-composed into
        # /s and run twice with source (pipe inside; then pipe + echo after >>).
        self.assertIn(b"bsh> echo 'seq 2 4 | wc -l' > /s\nbsh> source /s\n3\nbsh> echo 'echo E2E-OK' >> /s\n"
                      b"bsh> source /s\n3\nE2E-OK\nbsh> ", text)
        # Environment message: the child's environ = profile exports (+ temporary export), per pipe stage.
        self.assertIn(b"bsh> printenv\nSHELL=/bin/bsh\nFORM=server-headless\nbsh> FOO=bar printenv\n"
                      b"SHELL=/bin/bsh\nFORM=server-headless\nFOO=bar\nbsh> printenv | wc -l\n2\nbsh> ", text)
        # RAM directories: mkdir, empty listing, nested write, cd/pwd/relative names, rmdir rules.
        self.assertIn(b"bsh> mkdir /d\nbsh> ls /d\nbsh> seq 1 2 > /d/f\nbsh> ls /d\nf\nbsh> cd /d\nbsh> pwd\n/d\n"
                      b"bsh> ls\nf\nbsh> cat f\n1\n2\nbsh> echo hi > g\nbsh> ls\nf\ng\nbsh> cd /\nbsh> "
                      b"rm /d\nbsh: rm: /d: directory not empty\nbsh> rm /d/g\nbsh> rm /d/f\nbsh> rm /d\nbsh> "
                      b"ls /\n.berryver\nbin\netc\ns\nbsh> mkdir bin\nbsh: mkdir: bin: read-only archive\nbsh> "
                      b"mkdir /a/b\nbsh: mkdir: /a/b: not found\nbsh> ", text)
        self.assertIn(b"bsh> seq 2 4 | wc -l\n3\nbsh> sysinfo | wc -l\n4\nbsh> seq 9 | wc -l\n9\nbsh> ", text)
        # RAM files: written by a captured command, read back, appended, listed, removed.
        self.assertIn(b"bsh> seq 1 3 > /n\nbsh> cat /n\n1\n2\n3\nbsh> seq 9 >> /n\nbsh> cat /n\n1\n2\n3\n1\n", text)
        self.assertIn(b"bsh> ls /\n.berryver\nbin\netc\nn\nbsh> rm /n\nbsh> cat /n\nbsh: cat: /n: not found\nbsh> "
                      b"echo $SHELL\n/bin/bsh\nbsh> ", text)
        self.assertIn(b"cat .berryver\n0123abcd-dirty|level 1|v0.2.1-beta.15bsh> cat etc/x86-exec.manifest\ntrue 347072", text)
        self.assertIn(b"bsh> cat nosuch\nbsh: cat: nosuch: not found\nbsh> echo $?\n1\nbsh> pwd\n/\nbsh> cd /\nbsh> "
                      b"cd /tmp\nbsh: cd: /tmp: not found\nbsh> ls nosuch\nbsh: ls: nosuch: not found\nbsh> ", text)
        bad = {
            "semver": {**archive, "berryver": "0123abcd|level 1|v0.9.0"},
            "stamp shape": {**archive, "berryver": "hello"},
            "order": {**archive, "manifest": archive["manifest"].replace("true", "seq", 1)},
            "rows": {**archive, "manifest": archive["manifest"].splitlines()[0] + "\n"},
            "fields": {"berryver": archive["berryver"]},
        }
        for label, record in bad.items():
            with self.subTest(label=label):
                with self.assertRaises(ValueError):
                    S["check_archive"](record, ident)

    def test_disk_record_is_bound_to_the_dialogue(self):
        """virtio-blk data disk: the host-seeded pattern, the guest's one-sector
        write and the refusal texts are part of the byte-exact dialogue; the
        receipt's disk hash is the offline-recomputable image after the session."""
        text = S["expected_dialogue"](B, ["0123abcd", "89abcdef"], identity(), CLOCK, ARCHIVE)
        self.assertIn(b"bsh> blkinfo\nvda: 2048 sectors x 512 B\nbsh> blkrd 0\n"
                      b"00000000  48 4f 53 54 50 41 54 54 45 52 4e 30 30 30 31 0a  |HOSTPATTERN0001.|\n"
                      b"00000010  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00  |................|\nbsh> "
                      b"blkwr 7 BERRYBLK1\nbsh> blkrd 7\n"
                      b"00000000  42 45 52 52 59 42 4c 4b 31 00 00 00 00 00 00 00  |BERRYBLK1.......|\n"
                      b"00000010  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00  |................|\nbsh> "
                      b"blkrd 2048\nbsh: blkrd: 2048: out of range\nbsh> blkwr 2048 x\n"
                      b"bsh: blkwr: 2048: out of range\nbsh> blkwr 5 a b\n"
                      b"usage: blkinfo | blkrd <lba> | blkwr <lba> <text>\nbsh> blkinfo x\n"
                      b"usage: blkinfo | blkrd <lba> | blkwr <lba> <text>\nbsh> ", text)
        final = S["data_image_final"]()
        self.assertEqual(len(final), 2048 * 512)
        self.assertEqual(final[:16], b"HOSTPATTERN0001\n")
        self.assertEqual(final[7 * 512:7 * 512 + 16], b"BERRYBLK1" + bytes(7))
        self.assertEqual(set(final[16:7 * 512]) | set(final[8 * 512:]), {0}, "nothing else may be written")
        r = json.loads((self.ev / "receipt.json").read_text(encoding="utf-8"))
        self.assertEqual(r["disk"], {"sectors": 2048, "write_lba": 7, "text": "BERRYBLK1",
                                     "sha256_after": hashlib.sha256(final).hexdigest()})

    def test_identity_is_bound_to_the_dialogue(self):
        ident = identity()
        self.assertEqual(S["uname_line"](ident), b"BerryOS x86_64 0.2.1-beta.15\n")
        self.assertEqual(S["identity_lines"](ident), [
            b"os      BerryOS 0.2.1-beta.15", b"machine x86_64",
            b"board   x86-uefi-virt", b"form    server-headless"])
        tokens = ["0123abcd", "89abcdef"]
        text = S["expected_dialogue"](B, tokens, ident, CLOCK, ARCHIVE)
        self.assertIn(b"uname\nBerryOS x86_64 0.2.1-beta.15\nbsh> echo $?\n0\n", text)
        self.assertIn(b"seq 2 4\n2\n3\n4\nbsh> echo $?\n0\n", text)
        self.assertIn(b"seq 9 x\nseq: usage: seq [FIRST] LAST\nbsh> echo $?\n1\n", text)
        # Program discovery: type resolves manifest programs through the kernel
        # registry; Tab completion finishes tr<TAB>/sy<TAB> into whole programs.
        self.assertIn(b"type true\ntrue is /bin/true\nbsh> type seq\nseq is /bin/seq\nbsh> "
                      b"type nosuch\nnosuch not found\nbsh> true \nbsh> sysinfo \nos      BerryOS 0.2.1-beta.15\n", text)
        self.assertNotIn(b"\t", text)
        self.assertNotIn(b"aarch64", text)
        forged = S["expected_dialogue"](B, tokens, {**ident, "semver": "9.9.9"},
                                         CLOCK, ARCHIVE)
        self.assertNotEqual(text, forged)

    def test_expected_dialogue_matches_fixture_log(self):
        r = json.loads((self.ev / "receipt.json").read_text(encoding="utf-8"))
        self.assertEqual(hashlib.sha256(LOG).hexdigest(), r["log"])
        self.assertEqual(r["schema"], "berry.x86-headless-product.v15")
        self.assertEqual(B["body"](LOG), S["expected_dialogue"](B, r["tokens"], r["identity"], r["clock"], r["archive"]))
        S["check_clocks"](r["clock"])
        S["check_archive"](r["archive"], r["identity"])
        # The receipt's identity is the plan's: board/form + the archive stamp's semver.
        # The fixture is a real boot, so take the semver from its own .berryver line
        # instead of the synthetic identity() constant (the version moves with main).
        import re
        m = re.search(rb"\|v(0\.2\.1-beta\.\d+)bsh>", LOG)
        self.assertIsNotNone(m, "fixture log lacks the .berryver stamp")
        self.assertEqual(r["identity"], S["identity_of"](m.group(1).decode(), "x86-uefi-virt", "server-headless"))
        self.assertEqual(r["board"], r["identity"]["board"])
        self.assertEqual(r["form"], r["identity"]["form"])


if __name__ == "__main__":
    unittest.main()
