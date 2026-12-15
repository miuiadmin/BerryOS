"""Boot exit-only bsh + mismatch, or stdio bsh with and without output."""
import hashlib
import os
import stat
import json
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path


PREFIX = (b"X86 EFI kernel staged", b"X86 EFI EBS ok", b"X86 EFI kernel tables ok",
          b"BERRY x86 EFI kernel ok")
SUCCESS = (b"X86 bsh ELF pinned", b"X86 bsh pages ready",
           b"X86 bsh CRT argv + TLS ok, user mappings revoked",
           b"X86 bsh exit=1", b"X86 bsh missing stdin ok")
OUTPUT = (*SUCCESS[:2], b"bsh: no stdin; interactive needs a console input channel",
          b"X86 bsh output EOF", *SUCCESS[2:])
REJECT = (b"X86 bsh archive rejected",)


def complete(data, expected):
    lines = data.replace(b"\r\n", b"\n").split(b"\n")
    suffix = [*PREFIX, *expected, b""]
    return (lines[-len(suffix):] == suffix and lines.count(PREFIX[0]) == 1
            and not any(line.startswith((b"X86 bsh ", b"bsh: ", b"EXC panic", b"x86 panic"))
                        for line in lines[:-len(suffix)]))


SCHEMA = "berry.bsh-start.v1"
CASES = {"bsh-no-stdin": SUCCESS, "bsh-mismatch": REJECT,
         "bsh-stdio-none": SUCCESS, "bsh-stdio-output": OUTPUT}
CORE = ("_start", "bsh::interactive", "bsh::missing_stdin", "__berry_x86_process_exit")
CHANNEL = ("berry_libc_boot", "__berry_x86_channel_recv", "__berry_x86_channel_send")


def expected_pcs(case, addresses):
    names = CORE + CHANNEL if case.startswith("bsh-stdio-") else CORE
    if (not isinstance(addresses, dict) or set(addresses) != set(names)
            or any(type(i) is not int or not 0x200000 <= i < 0x800000 for i in addresses.values())
            or len(set(addresses.values())) != len(names)):
        raise ValueError(f"{case}: invalid symbol set")
    start, interactive, missing, exit_pc = [addresses[k] for k in CORE]
    if case == "bsh-mismatch":
        return []
    if case == "bsh-no-stdin":
        return [start, interactive, missing, exit_pc]
    boot_pc, recv, send = [addresses[k] for k in CHANNEL]
    if case == "bsh-stdio-none":
        # stderr tries a null handle; only its rejected send is expected.
        return [start, interactive, missing, send, exit_pc]
    return [start, boot_pc, recv, recv, interactive, missing, send, send, exit_pc]


def unique(pairs):
    result = {}
    for k, v in pairs:
        if k in result:
            raise ValueError(f"duplicate JSON key: {k}")
        result[k] = v
    return result


def digest(data):
    return hashlib.sha256(data).hexdigest()


def read_record(path):
    if not stat.S_ISREG(path.lstat().st_mode):
        raise ValueError(f"not a regular record: {path.name}")
    with path.open("rb") as source:
        data = source.read(262145)
    if len(data) > 262144:
        raise ValueError(f"oversized record: {path.name}")
    return data


def verify(directory, commit, pin):
    if (not re.fullmatch(r"[0-9a-f]{40}", commit) or directory.is_symlink()
            or {p.name for p in directory.iterdir()} != {name + ext for name in CASES for ext in (".log", ".json")}):
        raise ValueError("bad commit or incomplete four-boot set")
    hashes, cases = {}, {}
    for case, expected in CASES.items():
        log = read_record(directory / (case + ".log"))
        raw = read_record(directory / (case + ".json"))
        hashes[case + ".log"], hashes[case + ".json"] = digest(log), digest(raw)
        r = json.loads(raw, object_pairs_hook=unique)
        fields = {"schema", "case", "commit", "run", "elf", "kernel", "efi", "disk", "log", "symbols", "executed"}
        if (not isinstance(r, dict) or set(r) != fields or r["schema"] != SCHEMA
                or r["case"] != case or r["commit"] != commit or r["log"] != digest(log)
                or not complete(log, expected)):
            raise ValueError(f"{case}: incorrect identity or transcript")
        for key in ("run", "elf", "kernel", "efi", "disk"):
            if not isinstance(r[key], str) or not re.fullmatch(r"[0-9a-f]{64}", r[key]):
                raise ValueError(f"{case}: bad {key}")
        if (any(type(pc) is not int for pc in r["executed"])
                or not trace_runs_match(r["executed"], expected_pcs(case, r["symbols"]))):
            raise ValueError(f"{case}: wrong executed path")
        cases[case] = r
    plain, bad, none, output = cases.values()
    for key, count in (("run", 1), ("efi", 1), ("kernel", 3), ("elf", 3), ("disk", 4)):
        if len({r[key] for r in cases.values()}) != count:
            raise ValueError(f"unexpected {key} relationship")
    if (plain["kernel"] != bad["kernel"] or plain["symbols"] != bad["symbols"]
            or none["elf"] != output["elf"] or none["symbols"] != output["symbols"]):
        raise ValueError("cross-boot identity mismatch")
    fingerprint = digest(json.dumps(hashes, sort_keys=True, separators=(",", ":")).encode())
    if pin is not None and fingerprint != pin:
        raise ValueError("external receipt digest mismatch")
    return {"schema": SCHEMA, "commit": commit, "sha256": fingerprint,
            "cases": {name: {"pcs": len(r["executed"]), "elf": r["elf"]} for name, r in cases.items()}}


def drive(path):
    return str(path.absolute()).replace(",", ",,")


def trace_lines(raw):
    """Complete QEMU `-d exec` lines only: a line truncated when QEMU is
    signalled mid-write never parses. Consecutive repeats are kept: real
    executions repeat traced functions back to back."""
    pcs = []
    for line in raw.split(b"\n"):
        line = line.strip()
        if not line.startswith(b"Trace ") or not line.endswith(b"]"):
            continue
        found = re.search(rb"\[[^/\n]+/([a-fA-F0-9]+)/", line)
        if found is not None:
            pcs.append(int(found.group(1), 16))
    return pcs


def trace_runs(pcs):
    """Run-length view: one entry per maximal run of the same PC."""
    runs = []
    for pc in pcs:
        if runs and runs[-1][0] == pc:
            runs[-1][1] += 1
        else:
            runs.append([pc, 1])
    return runs


def trace_pcs(raw):
    """trace_lines with adjacent duplicates collapsed.

    QEMU can log one guest execution twice when a TB is re-entered after
    an internally resolved fault (no kernel or serial effect). The
    byte-exact transcript proves the real execution count, and the input
    family checkers are repeat-count agnostic, so artifacts collapse here.
    """
    pcs = []
    for pc in trace_lines(raw):
        if not pcs or pcs[-1] != pc:
            pcs.append(pc)
    return pcs


def trace_runs_match(events, target):
    """True when both have the same run sequence and every observed run is at
    least as long as expected. Extra repeats cover the QEMU re-entry artifact;
    shorter runs are real regressions and stay red."""
    observed, expected = trace_runs(events), trace_runs(target)
    return len(observed) == len(expected) and all(
        o[0] == e[0] and o[1] >= e[1] for o, e in zip(observed, expected)
    )


def boot(disk, code, variables, log, expected, addresses, record):
    with tempfile.TemporaryDirectory() as tmp:
        var = Path(tmp) / "vars.fd"
        shutil.copyfile(variables, var)
        cmd = ["qemu-system-x86_64", "-machine", "q35", "-accel", "tcg", "-m", "256",
               "-display", "none", "-vga", "none", "-monitor", "none", "-serial", "stdio",
               "-nic", "none", "-no-reboot",
               "-drive", f"if=pflash,format=raw,readonly=on,file={drive(code)}",
               "-drive", f"if=pflash,format=raw,file={drive(var)}",
               "-drive", f"if=none,id=os,format=raw,snapshot=on,file={drive(disk)}",
               "-device", "qemu-xhci", "-device", "usb-storage,drive=os,bootindex=0"]
        trace = Path(tmp) / "exec.log"
        ranges = ",".join(f"{va:#x}..{va:#x}" for va in addresses.values())
        cmd += ["-d", "exec,nochain", "-dfilter", ranges, "-D", str(trace)]
        with log.open("xb") as out, subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=out) as vm:
            try:
                deadline = time.monotonic() + 150
                while time.monotonic() < deadline:
                    data = log.read_bytes()
                    if complete(data, expected) and vm.poll() is None:
                        # The kernel parks. Require a complete, stable transcript.
                        time.sleep(0.25)
                        if vm.poll() is None and log.read_bytes() == data:
                            break
                        raise RuntimeError(f"unstable terminal receipt: {log}")
                    if (vm.poll() is not None or len(data) > 256 * 1024
                            or any(word in data for word in (b" failed", b"panic", SUCCESS[-1]+b"\n", REJECT[-1]+b"\n"))):
                        raise RuntimeError(f"invalid bsh boot receipt: {log}")
                    time.sleep(0.2)
                else:
                    raise RuntimeError(f"missing bsh boot receipt: {log}")
            finally:
                if vm.poll() is None:
                    vm.terminate()
                    try:
                        vm.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        vm.kill()
                        vm.wait()

        events = trace_lines(trace.read_bytes())
        target = expected_pcs(log.stem, addresses)
        if not trace_runs_match(events, target):
            raise RuntimeError(f"unexpected executed entry PCs: {events}, expected {target}")
        record.update(symbols=addresses, executed=events, log=digest(read_record(log)))
        with log.with_suffix(".json").open("x", encoding="utf-8") as out:
            json.dump(record, out, indent=2)
        print(log.name, expected[-1].decode(), events, flush=True)


def main(code, variables, logs, elf, kernel, efi, link_map, output_kernel=None):
    rows = link_map.read_text().splitlines()
    addresses = {}
    symbols = CORE if output_kernel is None else CORE + CHANNEL
    for symbol in symbols:
        row, = [r for r in rows if r.split() and r.split()[-1] == symbol]
        addresses[symbol] = int(row.split()[0], 16)
    if len(set(addresses.values())) != len(symbols):
        raise RuntimeError("aliased branch evidence")
    logs.mkdir(parents=True, exist_ok=True)
    original = elf.read_bytes()
    print("bsh ELF SHA-256:", hashlib.sha256(original).hexdigest(), flush=True)
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        if output_kernel is None:
            bad = work / "changed.elf"
            # Keep program headers and entry valid: the byte pin, not ELF syntax,
            # must catch a substitution, even outside the LOAD ranges.
            bad.write_bytes(original[:-1] + bytes([original[-1] ^ 1]))
            cases = [("bsh-no-stdin", elf, kernel, SUCCESS), ("bsh-mismatch", bad, kernel, REJECT)]
        else:
            cases = [("bsh-stdio-none", elf, kernel, SUCCESS),
                     ("bsh-stdio-output", elf, output_kernel, OUTPUT)]
        for name, binary, image_kernel, expected in cases:
            root = work / (name + ".cpi")
            disk = work / (name + ".img")
            subprocess.run([sys.executable, "tools/mkcpio.py", root, f"bin/bsh={binary}"], check=True)
            subprocess.run([sys.executable, "tools/mkfat.py", disk, "--size-mib", "4",
                            "--put", f"{efi}:/EFI/BOOT/BOOTX64.EFI", "--put", f"{image_kernel}:/KERNEL.ELF",
                            "--put", f"{root}:/ROOTFS.CPI"], check=True)
            record = {"schema": SCHEMA, "case": name, "commit": os.environ["BERRY_BSH_COMMIT"],
                      "run": os.environ["BERRY_BSH_CAPTURE"], "kernel": digest(image_kernel.read_bytes()),
                      "efi": digest(efi.read_bytes()), "elf": digest(binary.read_bytes()),
                      "disk": digest(disk.read_bytes())}
            boot(disk, code, variables, logs / (name + ".log"), expected, addresses, record)
    if output_kernel is not None:
        print(json.dumps(verify(logs, os.environ["BERRY_BSH_COMMIT"], None), sort_keys=True))


if __name__ == "__main__":
    if sys.argv[1:2] == ["--verify"]:
        try:
            if len(sys.argv) != 5:
                raise ValueError("usage: --verify LOG_DIR COMMIT SHA256")
            print(json.dumps(verify(Path(sys.argv[2]), sys.argv[3], sys.argv[4]), sort_keys=True))
        except (OSError, ValueError, RecursionError) as exc:
            print(json.dumps({"schema": SCHEMA, "error": str(exc)}), file=sys.stderr)
            sys.exit(1)
    else:
        main(*map(Path, sys.argv[1:]))
