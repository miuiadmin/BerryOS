#!/usr/bin/env python3
"""Boot the x86 BerryDump diagnostic disk through OVMF, not PVH."""

import argparse
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import tempfile
import time


VOLUME_OK = b"X86 EFI ELF staged and released"
BANNER = b"BerryDump V-5a device facts (V-5a-0)"
TERMINAL_CSI = re.compile(rb"\x1b\[[0-?]*[ -/]*[@-~]")


def diagnostic_complete(serial):
    """Require actual q35 facts from one complete diagnostic invocation."""
    step = 0
    volume_read = False
    for raw in serial.split(b"\n")[:-1]:  # A partially written line is not evidence.
        line = TERMINAL_CSI.sub(b"", raw).rstrip(b"\r")
        if line.startswith((b"BdsDxe:", b"ResetSystem")):
            step = 0
            volume_read = False
        elif line == VOLUME_OK:
            step = 0
            volume_read = True
        elif line.startswith(b"BerryDump V-5a"):
            step = int(volume_read and line == BANNER)
            volume_read = False
        elif step == 1 and re.fullmatch(rb"fw: .+ fw=0x[0-9a-f]+ uefi=0x[0-9a-f]+", line):
            step = 2
        elif step == 2 and re.fullmatch(rb"cfg: n=[1-9][0-9]* acpi20=[1-9][0-9]* dtb=0 other=[0-9]+", line):
            step = 3
        elif step == 3:
            tables = re.fullmatch(rb"xsdt: n=[1-9][0-9]* \[([^]]+)\]", line)
            if tables and {b"APIC", b"MCFG"}.issubset(tables[1].split()):
                step = 4
        elif step == 4 and re.fullmatch(rb"pci: n=[1-9][0-9]*", line):
            step = 5
        elif step == 5 and re.fullmatch(
            rb"pci\[[0-9]+\]: loc=[0-9]+/[0-9]+/[0-9]+ ven=[0-9a-f]{4} dev=[0-9a-f]{4} c=0c0330 XHCI", line
        ):
            step = 6
        if line.startswith(b"BerryDump done"):
            if step == 6 and line == b"BerryDump done":
                return True
            step = 0
    return False


PROMPT = b"x86-probe> "


def console_commands(challenge):
    return ((b"help", b"commands: echo help exit"),
            (b"echo " + challenge, challenge),
            (b"exitX", b"unknown command"), (b"exit", b"bye"))


def handoff_complete(serial, challenge):
    expected = (b"X86 EFI kernel staged", b"X86 EFI EBS ok",
                b"X86 EFI kernel tables ok", b"BERRY x86 EFI kernel ok",
                b"X86 EFI rootfs probe loaded",
                *(PROMPT + answer for _, answer in console_commands(challenge)),
                b"X86 EFI CPL3 ok n=128 irq=off")
    step = 0
    for raw in serial.split(b"\n")[:-1]:
        line = TERMINAL_CSI.sub(b"", raw).rstrip(b"\r")
        if line.startswith((b"BdsDxe:", b"ResetSystem")):
            step = 0
        elif line == expected[0]:
            step = 1
        elif step and line == expected[step]:
            step += 1
            if step == len(expected):
                return True
    return False


def drive(path):
    return str(path.absolute()).replace(",", ",,")


def smoke(image, firmware, variables, log, timeout, kernel_handoff=False):
    challenge = None
    sent = 0
    last_prompt = 0
    with tempfile.TemporaryDirectory(prefix="berrydump-x86-vars-") as scratch:
        var_copy = Path(scratch) / "vars.fd"
        shutil.copyfile(variables, var_copy)
        with log.open("xb") as output, log.with_name(log.name + ".qemu").open("xb") as errors:
            cmd = [
                "qemu-system-x86_64", "-machine", "q35", "-accel", "tcg", "-m", "256",
                "-display", "none", "-monitor", "none", "-serial", "stdio", "-nic", "none",
                "-drive", f"if=pflash,format=raw,readonly=on,file={drive(firmware)}",
                "-drive", f"if=pflash,format=raw,file={drive(var_copy)}",
                "-drive", f"if=none,id=probe,format=raw,snapshot=on,file={drive(image)}",
                "-device", "qemu-xhci", "-device", "usb-storage,drive=probe,bootindex=0",
            ]
            with subprocess.Popen(cmd, stdin=subprocess.PIPE if kernel_handoff else subprocess.DEVNULL,
                                  stdout=output, stderr=errors) as vm:
                deadline = time.monotonic() + timeout
                try:
                    while True:
                        serial = log.read_bytes()
                        if any(fail in serial for fail in (b"X86 EFI boot probe failed", b"X86 EFI kernel load failed",
                                                           b"X86 EFI handoff failed", b"BERRY x86 EFI kernel bad image",
                                                           b"X86 EFI CPL3 selftest failed", b"X86 EFI rootfs probe failed", b"EXC panic")):
                            raise ValueError(f"EFI boot probe failed; see {log}")
                        if kernel_handoff:
                            if serial.endswith(PROMPT) and len(serial) > last_prompt:
                                if challenge is None and re.search(rb"X86 EFI rootfs probe loaded\r?\nx86-probe> $", serial):
                                    challenge = secrets.token_hex(4).encode("ascii")
                                commands = console_commands(challenge) if challenge is not None else ()
                                expected = PROMPT + commands[sent - 1][1] + b"\n" + PROMPT if sent else PROMPT
                                if sent < len(commands) and serial.endswith(expected):
                                    command, _ = commands[sent]
                                    vm.stdin.write(command + (b"\r\n" if sent == 0 else b"\n"))
                                    vm.stdin.flush()
                                    sent += 1
                                    last_prompt = len(serial)
                            if challenge is not None and handoff_complete(serial, challenge):
                                return
                        elif diagnostic_complete(serial):
                            return
                        if vm.poll() is not None:
                            raise ValueError(f"QEMU exited {vm.returncode}; see {log}")
                        if time.monotonic() >= deadline:
                            raise ValueError(f"No complete EFI receipt; see {log}")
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
    parser.add_argument("--kernel-handoff", action="store_true")
    args = parser.parse_args()
    if args.timeout <= 0:
        parser.error("--timeout must be positive")
    try:
        smoke(args.image, args.code, args.vars, args.log, args.timeout, args.kernel_handoff)
    except (OSError, ValueError) as exc:
        parser.exit(1, f"BerryDump x86 EFI: {exc}\n")
    print(f"x86 EFI smoke completed; serial: {args.log}")


if __name__ == "__main__":
    main()
