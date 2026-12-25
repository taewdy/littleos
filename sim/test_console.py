"""The prompt a person uses to play the other party, and the launcher's arguments."""

import tempfile
import unittest
from pathlib import Path

import phone
from console import Console
from modem import Modem


class Prompt(unittest.TestCase):
    def setUp(self):
        self.now = 0.0
        self.modem = Modem(clock=lambda: self.now)
        self.modem.connected()
        self.lines = []
        self.console = Console(self.modem, None, self.lines.append)
        for command in ["ATE0", "AT+CSMS=1", "AT+CNMI=2,2,0,1,0", "AT+CLIP=1"]:
            self.modem.feed(command.encode() + b"\r")
        self.modem.take_output()

    def test_calls(self):
        self.console.run("ring +15550100")
        self.assertIn(b"RING", self.modem.take_output())
        self.modem.feed(b"ATA\r")
        self.assertIn("answered_by_phone", " ".join(self.lines))
        self.console.run("hangup")
        self.assertIn(b"NO CARRIER", self.modem.take_output())

    def test_message_text_is_kept_exactly(self):
        self.console.run('sms +15550100 안녕  "hi" it\'s; fine')
        (item,) = self.modem.queue
        self.assertIn("안녕  \"hi\" it's; fine".encode("utf-16-be"), item.tpdu)

    def test_named_sender_and_part_order(self):
        self.console.run("sms-from LittleBank Code 1234")
        self.assertEqual(self.modem.queue[0].tpdu[2], 0xD0)
        self.console.run("sms-parts 2,1,1 +15550100 " + "가" * 100)
        self.assertEqual(len(self.modem.queue), 4)

    def test_a_slow_modem(self):
        self.console.run("slow 2 70 silent")
        modem = self.modem
        self.assertEqual((modem.prompt_delay, modem.result_delay), (2, 70))
        self.assertTrue(modem.silent_while_sending)
        self.console.run("slow 0 0")
        self.assertFalse(modem.silent_while_sending)

    def test_mistakes_are_explained_and_do_not_raise(self):
        for line in ["nope", "ring abc", "sms", "hangup", "signal loud", "signal 40",
                     "network maybe", "fix 1", "fix 91 0", "dial-plan x", "sms 12",
                     "sms-parts 9 123 hi", "sms-parts x 123 hi", "send-plan x",
                     "slow 1", "slow 1 2 loud"]:  # fmt: skip
            with self.subTest(line=line):
                before = len(self.lines)
                self.assertTrue(self.console.run(line))
                self.assertGreater(len(self.lines), before)

    def test_every_command_is_in_help_and_quit_ends(self):
        self.console.run("help")
        for name in self.console.commands:
            self.assertIn(name, self.lines[-1])
        self.assertTrue(self.console.run("  "))
        self.assertFalse(self.console.run("quit"))


class Launcher(unittest.TestCase):
    def test_disk_is_created_once_and_kept(self):
        with tempfile.TemporaryDirectory() as folder:
            disk = Path(folder) / "new" / "phone.img"
            phone.ensure_disk(disk)
            size = disk.stat().st_size
            self.assertEqual(size % 512, 0)
            self.assertGreater(size, 1 << 20)
            with disk.open("r+b") as stream:
                stream.write(b"contacts")
            phone.ensure_disk(disk)
            self.assertEqual(disk.read_bytes()[:8], b"contacts")
            self.assertEqual(disk.stat().st_size, size)

    def test_a_disk_of_the_wrong_shape_is_refused(self):
        with tempfile.TemporaryDirectory() as folder:
            disk = Path(folder) / "phone.img"
            for content in (b"", b"x" * 513):
                disk.write_bytes(content)
                with self.assertRaises(ValueError):
                    phone.ensure_disk(disk)

    def test_devices_match_the_architecture(self):
        text = " ".join(phone.devices(Path("a,b.img"), "/tmp/s"))
        for part in [
            "virtio-mmio.force-legacy=false", "virtio-gpu-device,xres=480,yres=800",
            "virtio-keyboard-device", "virtio-tablet-device", "virtio-blk-device",
            "virtio-serial-device", "name=littleos.modem", "a,,b.img",
        ]:  # fmt: skip
            self.assertIn(part, text)


if __name__ == "__main__":
    unittest.main()
