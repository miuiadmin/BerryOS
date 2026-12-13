#!/usr/bin/env python3
"""Boot the x86 BerryDump diagnostic disk through OVMF, not PVH."""

import argparse
from pathlib import Path
import shutil
import subprocess
import tempfile
import time


MARKERS = (b"BerryDump V-5a device facts", b"fw:", b"cfg:", b"xsdt: n=", b"pci:", b"BerryDump done")


def diagnostic_complete(serial):
    progress = 0
    for line in serial.splitlines():
        if line.startswith(MARKERS[0]):
            progress = 1
        elif progress and line.startswith(MARKERS[progress]):
            progress += 1
            if progress == len(MARKERS):
                return True
    return False


def drive(path):
    return str(path.absolute()).replace(",", ",,")


def smoke(image, firmware, variables, log, timeout):
    with tempfile.TemporaryDirectory(prefix="berrydump-x86-vars-") as scratch:
        var_copy = Path(scratch) / "vars.fd"
        shutil.copyfile(variables, var_copy)
        with log.open("xb") as output:
            cmd = [
                "qemu-system-x86_64", "-machine", "q35", "-accel", "tcg", "-m", "256",
                "-display", "none", "-monitor", "none", "-serial", "stdio", "-nic", "none",
                "-drive", f"if=pflash,format=raw,readonly=on,file={drive(firmware)}",
                "-drive", f"if=pflash,format=raw,file={drive(var_copy)}",
                "-drive", f"if=none,id=probe,format=raw,snapshot=on,file={drive(image)}",
                "-device", "qemu-xhci", "-device", "usb-storage,drive=probe,bootindex=0",
            ]
            with subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT) as vm:
                deadline = time.monotonic() + timeout
                try:
                    while True:
                        serial = log.read_bytes()
                        if diagnostic_complete(serial):
                            return
                        if vm.poll() is not None:
                            raise ValueError(f"QEMU exited {vm.returncode}; see {log}")
                        if time.monotonic() >= deadline:
                            missing = [marker.decode() for marker in MARKERS if marker not in serial]
                            raise ValueError(f"EFI diagnostic did not finish: {missing}; see {log}")
                        time.sleep(0.25)
                finally:
                    if vm.poll() is None:
                        vm.terminate()
                        try:
                            vm.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            vm.kill()
                            vm.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    parser.add_argument("--code", type=Path, required=True)
    parser.add_argument("--vars", type=Path, required=True)
    parser.add_argument("--log", type=Path, required=True)
    parser.add_argument("--timeout", type=int, default=180)
    args = parser.parse_args()
    if args.timeout <= 0:
        parser.error("--timeout must be positive")
    try:
        smoke(args.image, args.code, args.vars, args.log, args.timeout)
    except (OSError, ValueError) as exc:
        parser.exit(1, f"BerryDump x86 EFI: {exc}\n")
    print(f"BerryDump x86 EFI diagnostic completed; serial: {args.log}")


if __name__ == "__main__":
    main()
