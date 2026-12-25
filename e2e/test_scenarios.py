"""Phone scenarios must fail for a phone that misbehaves. The phone here is scripted."""

import socket
import tempfile
import threading
import unittest
from pathlib import Path

import qemu  # noqa: F401  Adds the simulator to the import path.
from scenarios import dialling, incoming_sms
from screen import References, Screen
from server import Simulator

HERE = Path(__file__).parent


class ScriptedPhone:
    """Speaks modem.md to the simulator, optionally with one known mistake."""

    def __init__(self, results, mistake=None):
        self.results, self.mistake = results, mistake
        self.simulator = Simulator()
        self.modem, self.record = self.simulator.modem, self.simulator.modem.record
        self.typed, self.shade, self.link = "", 0, None

    def close(self):
        self.cut_power()
        self.simulator.close()

    def switch_on(self):
        self.link = socket.socket(socket.AF_UNIX)
        self.link.connect(self.simulator.path)
        self.thread = threading.Thread(target=self._run, args=(self.link,), daemon=True)
        self.thread.start()

    def cut_power(self):
        if self.link:
            mark = self.record.mark()
            self.link.shutdown(socket.SHUT_RDWR)
            self.thread.join(5)
            self.link.close()
            self.link = None
            self.record.wait("disconnected", 5, since=max(mark - 1, 0))

    def cut_power_losing_unflushed_writes(self):
        self.cut_power()

    def _run(self, link):
        try:
            self._talk(link)
        except OSError:
            pass  # The power went.

    def _talk(self, link):
        start = ["ATE0", "AT+CMEE=1", "AT+CSMS=1", "AT+CNMI=2,2,0,1,0", "AT+CLCC"]
        link.sendall("".join(f"{line}\r" for line in start).encode())
        data = b""
        while chunk := link.recv(4096):
            data += chunk
            while (at := data.find(b"+CMT:")) >= 0 and data.count(b"\r\n", at) >= 2:
                data = data[data.index(b"\r\n", data.index(b"\r\n", at) + 2) + 2 :]
                self.shade += 1
                if self.mistake != "never acknowledges":
                    link.sendall(b"AT+CNMA=1\r")

    def press(self, *keys):
        for key in keys:
            self.shade += 1
            if key == "call":
                blocked = self.mistake == "blocks calls" and self.modem.registration != "home"
                number = self.typed[:-1] if self.mistake == "drops a digit" else self.typed
                if not blocked:
                    self.link.sendall(f"ATD{number};\r".encode())
            elif key == "end":
                self.link.sendall(b"AT+CHUP\r")
            else:
                self.typed += key

    def show(self, step):
        return Screen(1, 1, bytes([self.shade % 256] * 3))

    def changed_from(self, before):
        if self.show("") == before:
            raise AssertionError("The screen did not change")

    def check(self):
        pass


class Scenarios(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.approving = References(self.root / "approved", approve=True)

    def play(self, module, case, mistake=None, references=None):
        phone = ScriptedPhone(self.root, mistake)
        try:
            module.scenario(phone, case, references or self.approving)
        finally:
            phone.close()

    def test_datasets_cover_what_was_agreed(self):
        dials = dialling.cases(HERE / "datasets/dialling.json")
        self.assertEqual(len(dials), 20)
        for number in ("000", "112", "119"):
            for network in ("no_sim", "searching", "denied"):
                self.assertIn(dialling.Dialling(number, network), dials)
        messages = incoming_sms.cases(HERE / "datasets/incoming_sms.json")
        long = [c for c in messages if len(c.text) > 600 and c.power_loss_after]
        self.assertGreater(len(long), 10)
        self.assertTrue(any(c.named for c in messages))

    def test_dialling_passes_for_a_correct_phone(self):
        for case in dialling.cases(HERE / "datasets/dialling.json"):
            with self.subTest(case=case.name):
                self.play(dialling, case)

    def test_dialling_catches_mistakes(self):
        case = dialling.Dialling("112", "searching")
        dialling_wait = {"blocks calls": "dial_attempt", "drops a digit": "Dialled '11'"}
        for mistake, message in dialling_wait.items():
            with self.subTest(mistake=mistake):
                with self.assertRaisesRegex(AssertionError, message):
                    self.play(dialling, case, mistake)

    def test_messages_pass_with_power_loss_between_any_parts(self):
        for case in incoming_sms.cases(HERE / "datasets/incoming_sms.json"):
            with self.subTest(case=case.name):
                self.play(incoming_sms, case)

    def test_missing_acknowledgement_and_unapproved_picture_fail(self):
        case = incoming_sms.Incoming("x", "LittleBank", "hi", named=True)
        with self.assertRaisesRegex(AssertionError, "No approved picture"):
            self.play(incoming_sms, case, references=References(self.root / "none"))
        with self.assertRaisesRegex(AssertionError, "sms_acknowledged"):
            self.play(incoming_sms, case, "never acknowledges")


if __name__ == "__main__":
    unittest.main()
