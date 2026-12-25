"""The exception criterion: ordinary interrupts and system calls pass, all else fails."""

import shutil
import tempfile
import unittest
from pathlib import Path

import guests
from cases import Case
from exceptions import ExceptionLog
from scenarios.boot import scenario

# Copied from QEMU 11.1.4 `-d int,guest_errors` output.
SVC = """Taking exception 2 [SVC] on CPU 0
...from EL0 to EL1
...with ESR 0x15/0x56000000
...with SPSR 0x60000000
...with ELR 0x40201048
...to EL1 PC 0x40200c00 PSTATE 0x3c5
"""
RETURN = "Exception return from AArch64 EL1 to AArch64 EL0 PC 0x40201048\n"
# An IRQ does not set ESR, so QEMU prints whatever the last exception left there.
IRQ = """Taking exception 5 [IRQ] on CPU 0
...from EL0 to EL1
...with ESR 0x24/0x92000000
...with SPSR 0x60000000
...with ELR 0x40201058
...to EL1 PC 0x40200c80 PSTATE 0x3c5
"""
ABORT = """Taking exception 4 [Data Abort] on CPU 0
...from EL0 to EL1
...with ESR 0x24/0x92000000
...with FAR 0x100000000000
...with SPSR 0x60000000
...with ELR 0x40201058
...to EL1 PC 0x40200c00 PSTATE 0x3c5
"""


class Lines(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "exceptions.log"
        self.path.write_bytes(b"")

    def check(self, *pieces, **options):
        log = ExceptionLog(self.path, **options)
        for piece in pieces:
            with self.path.open("ab") as stream:
                stream.write(piece.encode())
            log.check()
        return log

    def test_ordinary_entries_in_any_pieces(self):
        text = SVC + RETURN + IRQ + RETURN + IRQ.replace("from EL0", "from EL1")
        log = self.check(*(text[i : i + 7] for i in range(0, len(text), 7)))
        self.assertEqual((log.system_calls, log.interrupts), (1, 2))

    def test_where_programs_were_interrupted_in_any_pieces(self):
        """Only interrupts of a program count, not its system calls or the kernel."""
        text = SVC + RETURN + IRQ + RETURN + IRQ.replace("from EL0", "from EL1") + SVC + IRQ
        for size in (1, 7, 90, len(text)):
            with self.subTest(size=size):
                self.path.write_bytes(b"")
                log = self.check(*(text[i : i + size] for i in range(0, len(text), size)))
                self.assertEqual([at for _, at in log.interrupted], [0x40201058] * 2)

    def test_every_single_line_change_fails(self):
        """Dropping, repeating or altering any line must not slip through."""
        lines = (SVC + RETURN + IRQ + RETURN).splitlines(keepends=True)
        for index, line in enumerate(lines):
            variants = {
                "altered": [line.replace("0x", "x").replace("AArch64", "AArch32")
                            .replace("CPU 0", "CPU 1").replace("...from EL0", "...from EL2")],
                "extra": [line, "virtio-gpu: bad command\n"],
                "repeated": [line, line],
                "missing": [],
            }  # fmt: skip
            for name, new in variants.items():
                if "Exception return" in line and name in ("repeated", "missing"):
                    continue  # A lone return line is itself ordinary.
                changed = "".join(lines[:index] + new + lines[index + 1 :]) + RETURN
                with self.subTest(line=line, change=name):
                    self.path.write_bytes(b"")
                    with self.assertRaises(AssertionError):
                        self.check(changed)

    def test_every_other_exception_name_fails(self):
        """All names in arm_log_exception, target/arm/helper.c at v11.1.4."""
        for number, name in {
            1: "Undefined Instruction", 3: "Prefetch Abort", 4: "Data Abort",
            6: "FIQ", 7: "Breakpoint", 11: "Hypervisor Call", 12: "Hypervisor Trap",
            13: "Secure Monitor Call", 14: "Virtual IRQ", 15: "Virtual FIQ",
            16: "Semihosting call", 24: "Virtual SERR", 25: "Granule Protection Check",
            26: "NMI", 5: "SVC", 2: "IRQ", 99: "unknown",
        }.items():  # fmt: skip
            with self.subTest(name=name), self.assertRaises(AssertionError):
                self.path.write_bytes(b"")
                self.check(f"Taking exception {number} [{name}] on CPU 0\n")

    def test_service_faults_need_explicit_permission(self):
        with self.assertRaisesRegex(AssertionError, "Data Abort"):
            self.check(SVC + RETURN + ABORT)
        self.path.write_bytes(b"")
        log = self.check(SVC + RETURN + ABORT + IRQ, allowed_service_faults=1)
        self.assertEqual(log.service_faults, 1)
        for text in (ABORT * 2, ABORT.replace("from EL0", "from EL1"),
                     ABORT.replace("0x24/0x92", "0x25/0x96")):  # fmt: skip
            self.path.write_bytes(b"")
            with self.assertRaises(AssertionError):
                self.check(text, allowed_service_faults=1)

    def test_unfinished_garbage_is_not_ignored_forever(self):
        with self.assertRaises(AssertionError):
            self.check("x" * 5000)


@unittest.skipUnless(shutil.which("qemu-system-aarch64"), "QEMU is not installed")
class RealMachine(unittest.TestCase):
    def run_guest(self, payload, greeting=guests.GREETING, phone=False):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            image = guests.write_elf(root / "guest.elf", payload, greeting)
            case = Case("cortex-a57", 128, guests.GREETING, phone)
            scenario(image, case, root / "logs")

    def test_good_guests_pass(self):
        for name, payload in guests.GOOD.items():
            for phone in (False, True):
                with self.subTest(guest=name, phone=phone):
                    self.run_guest(payload, phone=phone)

    def test_real_faults_fail_for_the_right_reason(self):
        for name, (payload, reason) in guests.BAD.items():
            with self.subTest(guest=name):
                with self.assertRaisesRegex(AssertionError, reason):
                    self.run_guest(payload)

    def test_wrong_serial_line_fails(self):
        with self.assertRaisesRegex(AssertionError, "serial"):
            self.run_guest(guests.GOOD["quiet"], b"Hello, LittleOS kernel?\n")


if __name__ == "__main__":
    unittest.main()
