#!/usr/bin/env python3
"""Boot the x86 BerryDump diagnostic disk through OVMF, not PVH."""

import argparse
import json
from pathlib import Path
import re
import secrets
import shutil
import socket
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


STACK_OK = b"x86 entry registers and stack ok"
ABI_OK = b"x86 sysv amd64 call ok"
TLS_OK = b"x86 static TLS ok 32 80 8"
PROMPT = b"x86-probe> "


def boot_receipt(serial, window, tail):
    # Firmware may emit terminal controls up to EBS. From EBS onward require
    # the exact serial transcript, including the selected input path.
    staged = b"X86 EFI kernel staged"
    ebs = b"X86 EFI EBS ok"
    lines = serial.replace(b"\r\n", b"\n").split(b"\n")
    seen = False
    for i, raw in enumerate(lines):
        line = TERMINAL_CSI.sub(b"", raw).rstrip(b"\r")
        if line.startswith((b"BdsDxe:", b"ResetSystem")):
            seen = False
        elif seen and line in (staged, STACK_OK, ABI_OK, TLS_OK):
            return False
        elif line == staged:
            seen = True
        elif seen and line == ebs:
            gop = [b"X86 EFI GOP window drawn", b"X86 EFI input=ps2 ready"] if window else []
            return lines[i + 1:] == [b"X86 EFI kernel tables ok", b"BERRY x86 EFI kernel ok", *gop,
                                    b"X86 EFI rootfs user ELF entry=0x200080", b"X86 EFI user pages RX+RW-NX ok",
                                    STACK_OK, ABI_OK, TLS_OK, *tail]
    return False


def first_prompt_ready(serial, window=False):
    return boot_receipt(serial, window, [PROMPT])


def console_commands(challenge):
    return ((b"help", b"commands: echo help exit"),
            (b"echo " + challenge, challenge),
            (b"exitx", b"unknown command"), (b"exit", b"bye"))


def handoff_complete(serial, challenge, window=False):
    answers = [PROMPT + answer for _, answer in console_commands(challenge)]
    return boot_receipt(serial, window, [*answers, b"X86 EFI FS base restored",
                                        b"X86 EFI console grants closed",
                                        b"X86 EFI process exit=-37",
                                        b"X86 EFI CPL3 ok n=128 irq=off", b""])


def drive(path):
    return str(path.absolute()).replace(",", ",,")


def qmp_session(qmp, operation):
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(4)
        conn.connect(str(qmp))
        with conn.makefile("rwb") as wire:
            deadline = time.monotonic() + 8
            greeting = json.loads(wire.readline())
            if "QMP" not in greeting:
                raise ValueError("invalid QMP greeting")
            ident = 0

            def request(command, args):
                nonlocal ident
                ident += 1
                wire.write(json.dumps({"execute": command, "arguments": args, "id": ident}).encode() + b"\n")
                wire.flush()
                while time.monotonic() < deadline:
                    reply = json.loads(wire.readline())
                    if reply.get("id") == ident:
                        if "return" not in reply:
                            raise ValueError(f"QMP {command}: {reply}")
                        return reply["return"]
                raise ValueError(f"QMP {command} deadline expired")

            request("qmp_capabilities", {})
            operation(request)


def keyboard_line(command):
    # A unique slash in the response proves that the extended keypad path
    # was not swallowed. Keep ordinary Return coverage on the other commands.
    for byte in command:
        yield {32: "spc", 47: "kp_divide"}.get(byte, chr(byte))
    yield "kp_enter" if command.startswith(b"echo /") else "ret"


def send_keyboard(qmp, command):
    def type_line(request):
        for key in keyboard_line(command):
            request("input-send-event", {"events": [
                {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": key}}}
                for down in (True, False)
            ]})
            time.sleep(0.025)  # Drain the small i8042 queue between keys.
    qmp_session(qmp, type_line)


def capture_window(qmp, screenshot, challenge):
    qmp_session(qmp, lambda request: request("screendump", {"filename": str(screenshot.absolute())}))
    verify_window_pixels(screenshot.read_bytes(), challenge)


def verify_window_pixels(data, challenge):
    lines = (b"BerryOS x86 EFI console", b"", STACK_OK, ABI_OK, TLS_OK,
             *(PROMPT + answer for _, answer in console_commands(challenge)))
    verify_text_pixels(data, lines)


def verify_text_pixels(data, lines):
    magic, grid, maxval, pixels = data.split(b"\n", 3)
    width, height = map(int, grid.split())
    if magic != b"P6" or maxval != b"255" or not (640 <= width <= 4096 and 200 <= height <= 2160):
        raise ValueError("unexpected window screenshot geometry")
    if len(pixels) != width * height * 3:
        raise ValueError("truncated window screenshot")
    font_source = Path(__file__).resolve().parents[1] / "user/berry-fbcon/src/font_data.rs"
    glyphs = [bytes(int(v, 16) for v in re.findall(r"0x[0-9a-fA-F]{2}", row))
              for row in re.findall(r"^    /\*.*?\*/ \[(.*?)\],$", font_source.read_text(), re.M)]
    if len(glyphs) != 95 or any(len(g) != 16 for g in glyphs):
        raise ValueError("unexpected Berry glyph table")
    columns = max(map(len, lines))
    for text_row, text in enumerate(lines):
        for glyph_row in range(16):
            expected = b"".join(b"\xff\xff\xff" if glyphs[ch - 32][glyph_row] & (0x80 >> bit) else b"\0\0\0"
                                for ch in text.ljust(columns) for bit in range(8))
            start = (16 * text_row + glyph_row) * width * 3
            if pixels[start:start + len(expected)] != expected:
                raise ValueError(f"window glyphs differ at text row {text_row}, pixel row {glyph_row}")


def smoke(image, firmware, variables, log, timeout, kernel_handoff=False, screenshot=None, no_vga=False):
    challenge = None
    sent = 0
    last_prompt = 0
    with tempfile.TemporaryDirectory(prefix="berry-x86-", dir="/tmp") as scratch:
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
            if no_vga:
                cmd += ["-vga", "none"]
            qmp = Path(scratch) / "qmp.sock"
            if screenshot is not None:
                cmd += ["-qmp", f"unix:{qmp},server=on,wait=off"]
            with subprocess.Popen(cmd, stdin=subprocess.PIPE if kernel_handoff and screenshot is None else subprocess.DEVNULL,
                                  stdout=output, stderr=errors) as vm:
                deadline = time.monotonic() + timeout
                try:
                    while True:
                        serial = log.read_bytes()
                        if any(fail in serial for fail in (b"X86 EFI boot probe failed", b"X86 EFI kernel load failed",
                                                           b"X86 EFI handoff failed", b"BERRY x86 EFI kernel bad image",
                                                           b"X86 EFI CPL3 selftest failed", b"X86 EFI rootfs probe failed", b"X86 EFI keyboard init failed", b"EXC panic")):
                            raise ValueError(f"EFI boot probe failed; see {log}")
                        if kernel_handoff:
                            if serial.endswith(PROMPT) and len(serial) > last_prompt:
                                if challenge is None and first_prompt_ready(serial, screenshot is not None):
                                    prefix = b"/" if screenshot is not None else b""
                                    challenge = prefix + secrets.token_hex(4).encode("ascii")
                                commands = console_commands(challenge) if challenge is not None else ()
                                expected = PROMPT + commands[sent - 1][1] + b"\n" + PROMPT if sent else PROMPT
                                if sent < len(commands) and serial.endswith(expected):
                                    command, _ = commands[sent]
                                    if screenshot is not None:
                                        if b"X86 EFI input=ps2 ready" not in serial:
                                            raise ValueError("guest did not select PS/2 input")
                                        send_keyboard(qmp, command)
                                    else:
                                        vm.stdin.write(command + (b"\r\n" if sent == 0 else b"\n"))
                                        vm.stdin.flush()
                                    sent += 1
                                    last_prompt = len(serial)
                            if (challenge is not None and sent == len(console_commands(challenge))
                                    and handoff_complete(serial, challenge, screenshot is not None)):
                                if no_vga and any(marker in serial for marker in
                                                  (b"X86 EFI GOP window drawn", b"X86 EFI input=ps2 ready")):
                                    raise ValueError("unexpected GOP output without VGA")
                                if screenshot is not None:
                                    if b"X86 EFI GOP window drawn" not in serial:
                                        raise ValueError("guest did not start GOP window output")
                                    capture_window(qmp, screenshot, challenge)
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
    parser.add_argument("--screenshot", type=Path, help="check an actual QMP window capture (handoff mode)")
    parser.add_argument("--no-vga", action="store_true", help="omit the emulated VGA device")
    args = parser.parse_args()
    if args.timeout <= 0:
        parser.error("--timeout must be positive")
    if args.kernel_handoff and not (args.screenshot or args.no_vga):
        parser.error("handoff mode requires --screenshot (keyboard) or --no-vga (serial)")
    if args.screenshot and (args.no_vga or not args.kernel_handoff or args.screenshot.exists() or args.screenshot.is_symlink()):
        parser.error("--screenshot requires handoff mode and a new output path")
    try:
        smoke(args.image, args.code, args.vars, args.log, args.timeout, args.kernel_handoff, args.screenshot, args.no_vga)
    except (OSError, ValueError) as exc:
        parser.exit(1, f"BerryDump x86 EFI: {exc}\n")
    print(f"x86 EFI smoke completed; serial: {args.log}")


if __name__ == "__main__":
    main()
