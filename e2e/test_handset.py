"""Checks of the phone driver itself, on real QEMU with hand-encoded guests."""

import random
import shutil
import struct
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

import guests
from disk import DISCARD, FLUSH, MAGIC, SECTOR, Entry, after_power_loss, logged_disk, read_log
from handset import Handset
from screen import References, Screen


def picture(width=8, height=6, seed=1):
    return Screen(width, height, random.Random(seed).randbytes(width * height * 3))



class FakeHandset(Handset):
    """Shows one picture. Nothing runs."""

    def __init__(self, results, screen):
        self.results, self.screen = results, screen
        self.steps, self.words_unchecked, self._seen = 0, 0, None

    def glance(self):
        return self.screen

    def check(self):
        pass


class Folder(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)


class Pictures(Folder):
    def test_formats(self):
        screen = picture()
        self.assertEqual(Screen.from_png(screen.png()), screen)
        ppm = b"P6\n8 6\n255\n" + screen.pixels
        self.assertEqual(Screen.from_ppm(ppm), screen)
        for bad in (b"", ppm[:-1], ppm + b"x", ppm.replace(b"255", b"127")):
            with self.assertRaises(ValueError):
                Screen.from_ppm(bad)

    def test_pixels_that_look_like_white_space(self):
        """The first pixel may be a newline, which PPM readers often swallow."""
        pixels = b"\n \t" * 4
        self.assertEqual(Screen.from_ppm(b"P6\n2 2\n255\n" + pixels).pixels, pixels)

    def test_difference_counts_pixels(self):
        screen = picture()
        for x, y in ((0, 0), (7, 5), (3, 2)):
            pixels = bytearray(screen.pixels)
            pixels[(y * 8 + x) * 3 + 1] ^= 0x80
            other = Screen(8, 6, bytes(pixels))
            self.assertEqual(screen.difference(other), 1)
            self.assertEqual(screen.difference(other, 200), 0)
            self.assertEqual(
                screen.without([(x, y, 1, 1)]).difference(other.without([(x, y, 1, 1)])), 0
            )
        self.assertGreater(screen.difference(picture(6, 8)), 0)

    def test_crop(self):
        screen = picture()
        part = screen.crop((2, 1, 3, 4))
        self.assertEqual(part.pixels[:9], screen.pixels[(8 + 2) * 3 :][:9])
        with self.assertRaises(ValueError):
            screen.crop((6, 0, 3, 1))

    def test_references_need_approval_and_catch_changes(self):
        screen, folder = picture(), self.root / "approved"
        strict = References(folder)
        with self.assertRaisesRegex(AssertionError, "No approved picture"):
            strict.check("home", screen, self.root)
        References(folder, approve=True).check("home", screen, self.root)
        strict.check("home", screen, self.root)
        wrong = Screen(8, 6, bytes(255 - v for v in screen.pixels))
        with self.assertRaisesRegex(AssertionError, "pixels differ"):
            strict.check("home", wrong, self.root)
        self.assertTrue((self.root / "home.actual.png").exists())
        with self.assertRaises(AssertionError):
            strict.check("home", picture(6, 8), self.root)


def log_of(entries):
    raw = struct.pack("<QQQI", MAGIC, 1, 0, SECTOR).ljust(SECTOR, b"\0")
    for entry in entries:
        head = struct.pack("<QQQQ", entry.sector, entry.sectors, entry.flags, 0)
        raw += head.ljust(SECTOR, b"\0") + entry.data
    return raw


class PowerLoss(Folder):
    def test_reading_the_log(self):
        entries = [
            Entry(0, 1, 0, b"a" * 512), Entry(0, 0, FLUSH, b""),
            Entry(5, 9, DISCARD, b""), Entry(2, 2, 0, b"b" * 1024),
        ]  # fmt: skip
        raw = log_of(entries)
        self.assertEqual(read_log(raw), entries)
        self.assertEqual(read_log(raw + bytes(2048)), entries)
        self.assertEqual(read_log(raw[:-1]), entries[:3])
        self.assertEqual(read_log(b""), [])
        with self.assertRaises(ValueError):
            read_log(b"x" * 1024)

    def test_only_flushed_writes_are_certain(self):
        base = bytes(4 * 512)
        entries = [
            Entry(0, 1, 0, b"a" * 512), Entry(0, 0, FLUSH, b""),
            Entry(1, 2, 0, b"b" * 1024),
        ]  # fmt: skip
        self.assertEqual(
            after_power_loss(base, entries), b"a" * 512 + bytes(3 * 512)
        )
        outcomes = {after_power_loss(base, entries, seed) for seed in range(50)}
        self.assertGreater(len(outcomes), 5)
        for disk in outcomes:
            self.assertEqual((disk[:512], disk[1536:]), (b"a" * 512, bytes(512)))

    @unittest.skipUnless(shutil.which("qemu-io"), "qemu-io is not installed")
    def test_log_written_by_real_qemu(self):
        disk, log = self.root / "disk,1", self.root / "log"
        disk.write_bytes(bytes(1 << 16))
        script = ["write -P 0x61 0 512", "flush", "write -P 0x62 1024 1024"]
        options = logged_disk(disk, log)
        names = [v.replace(",,", "\0") for v in options[1::2]]
        text = [dict(f.split("=", 1) for f in v.split(",")) for v in names]
        image, writes = (t["filename"].replace("\0", ",,") for t in text[:2])
        spec = (
            f"driver=blklogwrites,file.driver=file,file.filename={image},"
            f"log.driver=file,log.filename={writes}"
        )
        command = ["qemu-io", "--image-opts"]
        for line in script:
            command += ["-c", line]
        # Aborting skips the flush that a clean close would add.
        subprocess.run([*command, "-c", "abort", spec], capture_output=True)
        entries = read_log(log.read_bytes())
        self.assertEqual([(e.sector, e.sectors, e.flags) for e in entries],
                         [(0, 1, 0), (0, 0, FLUSH), (2, 2, 0)])  # fmt: skip
        self.assertEqual(disk.read_bytes()[1024:2048], b"b" * 1024)
        lost = after_power_loss(bytes(1 << 16), entries)
        self.assertEqual(lost[:2048], b"a" * 512 + bytes(1536))


@unittest.skipUnless(shutil.which("qemu-system-aarch64"), "QEMU is not installed")
class RealMachine(Folder):
    def handset(self, payload, greeting=guests.GREETING):
        image = guests.write_elf(self.root / "guest.elf", payload, greeting)
        return Handset(image, self.root / "results")

    def test_controls_pictures_and_power(self):
        with self.handset(guests.GOOD["interrupts and system calls"]) as phone:
            phone.switch_on()
            phone.record.wait("connected", 5)
            phone.press("1", "*", "#", "up", "select", "back", "call", "end",
                        "soft left", "soft right", "delete")  # fmt: skip
            phone.touch(0, 0)
            phone.touch(479, 799)
            phone.show("First look")
            self.assertTrue((phone.results / "01-first-look.png").exists())
            with self.assertRaisesRegex(AssertionError, "did not change"):
                phone.changed_from(phone.glance(), timeout=0.5)
            phone.cut_power()
            with self.assertRaisesRegex(AssertionError, "off"):
                phone.check()
            phone.switch_on()
            time.sleep(0.5)
            phone.check()
            self.assertGreater(phone._exceptions.system_calls, 0)
            self.assertGreater(phone._exceptions.interrupts, 0)
            phone.cut_power_losing_unflushed_writes()
            phone.switch_on()

    def test_faults_and_stray_output_fail_a_scenario(self):
        abort, reason = guests.BAD["data abort in a service"]
        for payload, greeting, message in (
            (abort, guests.GREETING, reason),
            (guests.GOOD["quiet"], guests.GREETING + b"oops\n", "serial"),
        ):
            with self.subTest(message=message):
                with self.assertRaisesRegex(AssertionError, message):
                    with self.handset(payload, greeting) as phone:
                        phone.switch_on()
                        time.sleep(0.7)

    def test_a_missing_action_fails(self):
        with self.handset(guests.GOOD["quiet"]) as phone:
            phone.switch_on()
            phone.press("1", "call")
            with self.assertRaisesRegex(AssertionError, "dial_attempt"):
                phone.record.wait("dial_attempt", 0.5, number="1")


if __name__ == "__main__":
    unittest.main()
