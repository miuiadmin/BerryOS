"""Boot exit-only bsh + mismatch, or stdio bsh with and without output."""
import hashlib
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


def drive(path):
    return str(path.absolute()).replace(",", ",,")


def boot(disk, code, variables, log, expected, addresses):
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

        events = [int(v, 16) for v in re.findall(rb"\[[^/\n]+/([a-fA-F0-9]+)/", trace.read_bytes())]
        target = [] if expected == REJECT else list(addresses.values())[:4]
        if expected == OUTPUT:
            start, interactive, missing, exit_pc = target
            recv = addresses["__berry_x86_channel_recv"]
            send = addresses["__berry_x86_channel_send"]
            target = [start, addresses["berry_libc_boot"], recv, recv, interactive, missing, send, send, exit_pc]
        elif expected == SUCCESS and "__berry_x86_channel_send" in addresses:
            # stderr still calls send(0, ...). The kernel must deny it without
            # emitting any payload, handing out a gift or accepting EOF.
            target.insert(-1, addresses["__berry_x86_channel_send"])
        if events != target:
            raise RuntimeError(f"unexpected executed entry PCs: {events}, expected {target}")
        log.with_suffix(".json").write_text(json.dumps({"symbols": addresses, "executed": events}, indent=2))
        print(log.name, expected[-1].decode(), events, flush=True)


def main(code, variables, logs, elf, kernel, efi, link_map, output_kernel=None):
    rows = link_map.read_text().splitlines()
    addresses = {}
    symbols = ["_start", "bsh::interactive", "bsh::missing_stdin", "__berry_x86_process_exit"]
    if output_kernel is not None:
        symbols.extend(["berry_libc_boot", "__berry_x86_channel_recv", "__berry_x86_channel_send"])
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
            boot(disk, code, variables, logs / (name + ".log"), expected, addresses)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
