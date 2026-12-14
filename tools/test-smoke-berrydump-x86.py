"""Verify OVMF serial receipt acceptance without starting QEMU."""

from pathlib import Path
import runpy
import unittest


SMOKE = runpy.run_path(str(Path(__file__).with_name("smoke-berrydump-x86.py")))
CHECK = SMOKE["diagnostic_complete"]
def HANDOFF(data):
    return SMOKE["handoff_complete"](data, b"test123")
VOLUME_OK = b"X86 EFI ELF staged and released"
FACTS = (
    b"BerryDump V-5a device facts (V-5a-0)",
    b"fw: EDK II fw=0x10000 uefi=0x20046",
    b"cfg: n=10 acpi20=1 dtb=0 other=9",
    b"xsdt: n=3 [FACP APIC MCFG]",
    b"pci: n=6",
    b"pci[2]: loc=0/2/0 ven=1b36 dev=000d c=0c0330 XHCI",
    b"BerryDump done",
)


def serial(*lines):
    return b"\r\n".join((*lines, b""))


class ReceiptTest(unittest.TestCase):
    def test_measured_facts(self):
        self.assertTrue(CHECK(serial(b"\x1b[2JBdsDxe: starting Boot0001", VOLUME_OK, *FACTS)))

    def test_volume_read_is_required_in_same_boot(self):
        self.assertFalse(CHECK(serial(*FACTS)))
        self.assertFalse(CHECK(serial(VOLUME_OK, b"BdsDxe: starting Boot0002", *FACTS)))

    def test_requires_acpi_and_xhci(self):
        for index, fake in [(1, b"fw:"), (2, b"cfg: n=0 acpi20=0 dtb=0 other=0"),
                            (3, b"xsdt: n=1 [FACP]"), (4, b"pci: bs absent"),
                            (5, b"pci[2]: loc=0/2/0 ven=1b36 dev=000d c=010601 storage?")]:
            with self.subTest(fake=fake):
                self.assertFalse(CHECK(serial(VOLUME_OK, *FACTS[:index], fake, *FACTS[index + 1:])))

    def test_real_kernel_handoff_needs_ordered_table_and_kernel_lines(self):
        staged, ebs, tables, kernel = (b"X86 EFI kernel staged", b"X86 EFI EBS ok",
                                       b"X86 EFI kernel tables ok", b"BERRY x86 EFI kernel ok")
        userspace = b"X86 EFI CPL3 ok n=128 irq=off"
        rootfs = b"X86 EFI rootfs user ELF entry=0x200080"
        pages = b"X86 EFI user pages RX+RW-NX ok"
        stack = b"x86 entry registers and stack ok"
        abi = b"x86 sysv amd64 call ok"
        answers = (b"x86-probe> commands: echo help exit", b"x86-probe> test123",
                   b"x86-probe> unknown command", b"x86-probe> bye")
        prefix = (staged, ebs, tables, kernel, rootfs, pages)
        tls = b"x86 static TLS ok 32 80 8"
        restored = b"X86 EFI FS base restored"
        closed = b"X86 EFI console grants closed"
        exited = b"X86 EFI process exit=-37"
        complete = (*prefix, stack, abi, tls, *answers, restored, closed, exited, userspace)
        # An older boot used only two qwords. It must not qualify as this probe.
        self.assertFalse(HANDOFF(serial(*prefix, stack, abi, b"x86 static TLS ok", *answers, restored, closed, exited, userspace)))
        self.assertTrue(HANDOFF(serial(*complete)))
        self.assertFalse(HANDOFF(serial(*complete[:-2], b"X86 EFI process exit=37", userspace)))
        window = (*prefix[:4], b"X86 EFI GOP window drawn", b"X86 EFI input=ps2 ready", *complete[4:])
        self.assertTrue(SMOKE["handoff_complete"](serial(*window), b"test123", True))
        self.assertFalse(HANDOFF(serial(*window)))
        self.assertFalse(SMOKE["handoff_complete"](serial(*complete), b"test123", True))
        self.assertFalse(HANDOFF(serial(staged, tls, *complete[1:])))
        for i, line in enumerate(complete):
            with self.subTest(missing=line):
                self.assertFalse(HANDOFF(serial(*complete[:i], *complete[i + 1:])))
                self.assertFalse(HANDOFF(serial(*complete[:i], line, *complete[i:])))
            if i >= 1:
                self.assertFalse(HANDOFF(serial(*complete[:i-1], line, complete[i-1], *complete[i+1:])))
        for receipt in [(abi, stack, tls), (stack, abi, abi, tls), (stack, stack, abi, tls),
                        (stack, abi + b" later", tls), (stack, b"ResetSystem", abi, tls),
                        (stack, abi, tls + b" later"), (stack, abi, b"ResetSystem", tls)]:
            with self.subTest(receipt=receipt):
                self.assertFalse(HANDOFF(serial(*prefix, *receipt, *answers, restored, closed, exited, userspace)))
        self.assertFalse(HANDOFF(serial(*prefix, stack, abi, tls, answers[0], b"x86-probe> wrong", *answers[2:], restored, closed, exited, userspace)))
        self.assertFalse(HANDOFF(serial(staged, ebs, tables, kernel, userspace)))
        self.assertFalse(HANDOFF(serial(staged, ebs, tables, kernel)))
        self.assertFalse(HANDOFF(serial(staged, ebs, kernel)))
        self.assertFalse(HANDOFF(serial(staged, kernel)))
        self.assertFalse(HANDOFF(serial(staged, kernel, ebs)))
        self.assertFalse(HANDOFF(serial(*prefix[:3], b"BdsDxe: starting Boot0002", *complete[3:])))
        self.assertFalse(HANDOFF(serial(*complete)[:-2]))
        self.assertFalse(HANDOFF(serial(VOLUME_OK, *FACTS)))

    def test_keypad_challenge_preserves_regular_return(self):
        keys = SMOKE["keyboard_line"]
        self.assertEqual(list(keys(b"echo /a9")),
                         ["e", "c", "h", "o", "spc", "kp_divide", "a", "9", "kp_enter"])
        self.assertEqual(list(keys(b"help")), ["h", "e", "l", "p", "ret"])

    def test_first_prompt_requires_same_boot_and_all_user_receipts(self):
        ready = SMOKE["first_prompt_ready"]
        kernel = (b"X86 EFI kernel staged", b"X86 EFI EBS ok", b"X86 EFI kernel tables ok", b"BERRY x86 EFI kernel ok")
        window = (b"X86 EFI GOP window drawn", b"X86 EFI input=ps2 ready")
        image = (b"X86 EFI rootfs user ELF entry=0x200080", b"X86 EFI user pages RX+RW-NX ok")
        stack = b"x86 entry registers and stack ok"
        abi = b"x86 sysv amd64 call ok"
        tls = b"x86 static TLS ok 32 80 8"
        prompt = b"x86-probe> "
        valid = serial(*kernel, *image, stack, abi, tls) + prompt
        self.assertTrue(ready(valid))
        self.assertTrue(ready(valid.replace(b"\r\n", b"\n")))
        self.assertFalse(ready(valid[:-1]))
        self.assertFalse(ready(valid, True))
        self.assertTrue(ready(serial(*kernel, *window, *image, stack, abi, tls) + prompt, True))
        self.assertFalse(ready(serial(*kernel, *reversed(window), *image, stack, abi, tls) + prompt, True))
        for lines in [(stack, abi), (abi, tls), (abi, stack, tls), (stack, tls, abi),
                      (stack, abi, tls[:-1]), (stack, abi, tls, tls), (tls, stack, abi, tls),
                      (b"prefix " + stack, abi, tls), (stack, abi, b"ResetSystem", tls)]:
            with self.subTest(lines=lines):
                self.assertFalse(ready(serial(*kernel, *image, *lines) + prompt))

    def test_window_rejects_sparse_white_pixels(self):
        pixels = bytearray(640 * 200 * 3)
        for row in (4, 36):
            for cell in range(6):
                offset = 3 * (row * 640 + cell * 8)
                pixels[offset:offset + 3] = b"\xff\xff\xff"
        with self.assertRaisesRegex(ValueError, "window glyphs differ"):
            SMOKE["verify_window_pixels"](b"P6\n640 200\n255\n" + pixels, b"test123")

    def test_window_binds_pixels_to_this_challenge(self):
        import re

        font = Path(__file__).resolve().parents[1] / "user/berry-fbcon/src/font_data.rs"
        glyphs = [bytes.fromhex(row.replace("0x", "").replace(",", ""))
                  for row in re.findall(r"/\*[^\n]*?\*/ \[([^\]\n]+)\],", font.read_text())]
        pixels = bytearray(640 * 200 * 3)
        lines = (b"BerryOS x86 EFI console", b"", b"x86 entry registers and stack ok", b"x86 sysv amd64 call ok",
                 b"x86 static TLS ok 32 80 8", b"x86-probe> commands: echo help exit", b"x86-probe> aabb1122",
                 b"x86-probe> unknown command", b"x86-probe> bye")
        for line_number, line in enumerate(lines):
            for column, char in enumerate(line):
                for y, mask in enumerate(glyphs[char - 32]):
                    for x in range(8):
                        if mask & (128 >> x):
                            offset = 3 * ((16 * line_number + y) * 640 + 8 * column + x)
                            pixels[offset:offset + 3] = b"\xff\xff\xff"
        ppm = b"P6\n640 200\n255\n" + pixels
        verify = SMOKE["verify_window_pixels"]
        verify(ppm, b"aabb1122")
        with self.assertRaisesRegex(ValueError, "text row 6"):
            verify(ppm, b"ccdd3344")
        for row in (4, 3):
            pixels[row * 16 * 640 * 3:(row + 1) * 16 * 640 * 3] = bytes(16 * 640 * 3)
            with self.assertRaisesRegex(ValueError, f"text row {row}"):
                verify(b"P6\n640 200\n255\n" + pixels, b"aabb1122")

    def test_qmp_keys_have_balanced_press_and_release(self):
        from unittest.mock import patch

        keys = []
        send = SMOKE["send_keyboard"]

        def session(_socket, operation):
            def request(name, arguments):
                self.assertEqual(name, "input-send-event")
                press, release = (event["data"] for event in arguments["events"])
                self.assertIs(press["down"], True)
                self.assertIs(release["down"], False)
                self.assertEqual(press["key"], release["key"])
                self.assertEqual(press["key"]["type"], "qcode")
                keys.append(press["key"]["data"])
            operation(request)

        with patch.dict(send.__globals__, qmp_session=session), patch.object(SMOKE["time"], "sleep"):
            send(None, b"a 9")
        self.assertEqual(keys, ["a", "spc", "9", "ret"])

    def test_no_incomplete_or_cross_boot_receipt(self):
        self.assertFalse(CHECK(serial(VOLUME_OK, *FACTS)[:-2]))
        self.assertFalse(CHECK(serial(VOLUME_OK, *FACTS[:-1], b"BerryDump done later")))
        for boundary in [b"\x1b[2JBdsDxe: loading Boot0002", FACTS[0], b"BerryDump V-5a truncated"]:
            self.assertFalse(CHECK(serial(VOLUME_OK, *FACTS[:4], boundary, *FACTS[4:])))
        self.assertTrue(CHECK(serial(VOLUME_OK, *FACTS[:4], VOLUME_OK, *FACTS)))


if __name__ == "__main__":
    unittest.main()
