"""Phone scenarios must fail for a phone that misbehaves. The phone here is scripted."""

import json
import re
import socket
import struct
import tempfile
import threading
import time
import unittest
from pathlib import Path
from types import SimpleNamespace

import qemu  # noqa: F401  Adds the simulator to the import path.
from disk import FLUSH
from person import WAYS
from record import Record
from run_phone import SCENARIOS
from scenarios import (
    busy_modem,
    damage,
    dialling,
    early_sms,
    hang,
    incoming_sms,
    location_interval,
    revoking,
    unknown_time,
)
from screen import References, Screen
from server import Simulator
from words import Line

HERE = Path(__file__).parent


class ScriptedPhone:
    """Speaks modem.md to the simulator, optionally with one known mistake."""

    def __init__(self, results, mistake=None):
        self.results, self.mistake = results, mistake
        self.simulator = Simulator()
        self.modem, self.record = self.simulator.modem, self.simulator.modem.record
        self.typed, self.shade, self.link = "", 0, None
        self.touches = 0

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

    def press(self, *keys, hold=0):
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

    def touch(self, x, y, hold=0):
        """The dialler of person.py, after two touches that open it."""
        self.shade += 1
        self.touches += 1
        if self.touches <= 2:
            return
        if y > 600:
            self.press("call" if y == 640 else "end")
        else:
            self.press("123456789*0#"[(y - 268) // 92 * 3 + x // 160])

    def first_picture(self):
        pass

    def settled(self):
        return self.show("")

    def look(self, references, name, says, ignore=()):
        references.check(name, Screen(1, 1, bytes(3)), self.results)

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
        self.assertEqual(len(dials), 40)
        for number in ("000", "112", "119"):
            for network in ("no_sim", "searching", "denied"):
                for way in WAYS:
                    self.assertIn(dialling.Dialling(number, network, way), dials)
        messages = incoming_sms.cases(HERE / "datasets/incoming_sms.json")
        for case in messages:
            # Every line has a number, so that any lost piece shows.
            if len(case.text) > 100:
                self.assertGreater(len(set(re.findall("[0-9]{3}", case.text))), 15)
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

    def test_every_dataset_loads_with_distinct_names(self):
        for group, module in SCENARIOS.items():
            with self.subTest(group=group):
                names = [c.name for c in module.cases(HERE / f"datasets/{group}.json")]
                self.assertTrue(names)
                self.assertEqual(len(set(names)), len(names))

    def test_unknown_plans_are_refused(self):
        for group, content in (
            ("calls", {"number": "1", "outgoing": ["explode"], "incoming": []}),
            ("crash", {"services": ["init"], "moments": ["idle"]}),
            ("revoking", {"actions": ["stop sharing"], "contacts": [["A", "1"]]}),
            ("hang", {"ending": {"calls": ["active"], "press": ["never"]}, "others_in_call": [],
                      "another_caller": [], "never_answers": [],
                      "idle": {"services": [], "sharing": []}}),
            ("early_sms", {"refused": [], "disks": ["lost"], "read_speeds": [None], "sent": []}),
            ("busy_modem", {"silent_modem": [True], "actions": ["wait"]}),
            ("damage", [{"spot": "everything", "bit": 0}]),
            ("location_interval", {"interval_minutes": 20}),
            ("unknown_time", {"stamped": "2020-01-01T00:00:00+00:00"}),
        ):
            path = self.root / "data.json"
            path.write_text(json.dumps(content))
            with self.subTest(group=group), self.assertRaises(ValueError):
                SCENARIOS[group].cases(path)

    def test_a_round_off_its_interval_fails(self):
        phone = SimpleNamespace(measurements={})
        for good in (898, 900, 910):
            location_interval.judge(phone, good, 15)
        # At once, a little early, and a wait that the change a minute later began again.
        for bad in (0, 897, 911, 960):
            with self.subTest(bad), self.assertRaisesRegex(AssertionError, "15 minutes"):
                location_interval.judge(phone, bad, 15)

    def test_a_text_in_the_wrong_place_fails(self):
        lines = [Line("New message", 162, 79, (0, 0)), Line("Nobody knows when", 276, 79, (0, 0)),
                 Line("After all others", 368, 79, (0, 0))]  # fmt: skip
        unknown_time.judge_order(lines, ["Nobody knows when", "After all others"])
        for wrong in (["After all others", "Nobody knows when"], ["Missing"]):
            with self.subTest(wrong), self.assertRaises(AssertionError):
                unknown_time.judge_order(lines, wrong)
        with self.assertRaisesRegex(AssertionError, "2 times"):
            unknown_time.judge_order([*lines, lines[1]], ["Nobody knows when"])

    def test_a_position_text_with_a_made_up_time_fails(self):
        phone = SimpleNamespace(record=Record())
        phone.record.add("sms_sent", number="1", text="Here\nAt 1970-01-01 00:00 UTC+00:00")
        with self.assertRaisesRegex(AssertionError, "1970"):
            unknown_time.given_text(phone, "1", "Here", 0)

    def test_a_late_command_fails_and_is_measured(self):
        phone = SimpleNamespace(record=Record(), measurements={})
        press = lambda: phone.record.add("dial_attempt", number="000")  # noqa: E731
        busy_modem.measured(phone, "dial", press, "dial_attempt", 0, 0)
        self.assertLess(phone.measurements["dial, key to modem"], 1)

        def late():
            phone.record.add("dial_attempt", number="000")
            phone.record.events[-1].at += busy_modem.LIMIT + 1

        with self.assertRaisesRegex(AssertionError, "acceptable"):
            busy_modem.measured(phone, "dial", late, "dial_attempt", 0, 1)
        # A silent modem gets no command before it listens again.
        busy_modem.measured(phone, "dial", late, "dial_attempt", time.time() + 5, 2)

    def test_the_sharing_indicator_has_to_go(self):
        blank = bytes([244]) * (480 * 800 * 3)
        marked = bytearray(blank)
        marked[(20 * 480 + 200) * 3] = 0
        phone = SimpleNamespace(check=lambda: None)
        phone.glance = lambda: Screen(480, 800, blank)
        revoking.wait_until_not_shared(phone, 0.2)
        phone.glance = lambda: Screen(480, 800, bytes(marked))
        with self.assertRaisesRegex(AssertionError, "still shows"):
            revoking.wait_until_not_shared(phone, 0.2)

    def test_only_a_power_cut_allows_a_split_or_one_repeated_part(self):
        text = "".join(f"{n:03d}" + "가" * 64 for n in range(1, 4))
        case = incoming_sms.Incoming("x", "+15550100", text)
        for parts in (None, (3, 1, 2), (1, 1, 2, 2, 3)):
            uncut = incoming_sms.replace(case, parts=parts)
            self.assertEqual(incoming_sms.acceptable(uncut), ["001002003"])

        def allowed(parts, cut):
            return incoming_sms.acceptable(
                incoming_sms.replace(case, parts=parts, power_loss_after=cut)
            )

        self.assertIn("003001002", allowed((3, 1, 2), 1))
        self.assertIn("001001002003", allowed((1, 1, 2, 2, 3), 1))
        self.assertIn("001002002003", allowed(None, 1))
        for parts in (None, (3, 1, 2), (1, 1, 2, 2, 3)):
            for cut in range(1, len(parts or "123")):
                for shown in allowed(parts, cut):
                    numbers = re.findall("[0-9]{3}", shown)
                    self.assertEqual(set(numbers), {"001", "002", "003"})
                    self.assertLessEqual(len(numbers), 4)
                for wrong in ("001002003001002003", "001002", "001001001002003",
                              "002001003", "001002001002003"):  # fmt: skip
                    self.assertNotIn(wrong, allowed(parts, cut))

    def test_a_hang_needs_proof(self):
        """Many interrupts at one address, not just time that passed."""
        loop = [(at / 10, 0x5000) for at in range(20)]
        busy = [(at / 10, 0x1000 + at) for at in range(20)]
        self.assertEqual(hang.stuck_at(loop), (0x5000, 0.0, 1.9))
        self.assertEqual(hang.stuck_at(loop + busy[:10])[0], 0x5000)
        for healthy in ([], busy, loop[:4], loop[:8] + busy):
            self.assertIsNone(hang.stuck_at(healthy))

    def hung(self, stops, record=None):
        """A phone whose log shows these seconds and addresses from now on."""
        start = time.time()
        return SimpleNamespace(
            record=record or Record(), measurements={}, check=lambda: None,
            type_on_serial=lambda data: None,
            interrupted=lambda since: [
                (start + at, place) for at, place in stops
                if since <= start + at <= time.time()
            ],
        )  # fmt: skip

    def test_a_hang_that_never_was_or_lasts_wrongly_fails(self):
        def loop(seconds):
            return [(0.01 + at / 10, 0x5000) for at in range(int(seconds * 10))]

        good = hang.Stuck(self.hung(loop(2.1)), "location")
        good.wait_until_stuck()
        good.wait_until_ended()
        for stops, message in (([], "did not hang"), (loop(1.0), "its limit is"),
                               (loop(4.5), "its limit is"), (loop(60), "nothing ended it")):  # fmt: skip
            with self.subTest(message=message), self.assertRaisesRegex(AssertionError, message):
                stuck = hang.Stuck(self.hung(stops), "location")
                stuck.wait_until_stuck()
                stuck.wait_until_ended()

    def test_a_hang_of_the_wrong_service_fails(self):
        loop = [(0.01 + at / 10, 0x5000) for at in range(21)]
        for service, restarted in (("ui", True), ("phone", False)):
            phone = self.hung(loop)
            phone.record.wait = lambda *a, **k: Record.wait(phone.record, "command", 0.2, **k)
            stuck = hang.Stuck(phone, service)
            if restarted:
                phone.record.add("command", text="ATE0")
            stuck.place = 0x5000
            with self.subTest(service=service), self.assertRaises(AssertionError):
                stuck.check_who()

    def test_a_late_or_missing_hang_up_fails(self):
        phone = SimpleNamespace(record=Record(), measurements={}, check=lambda: None)
        phone.glance = lambda: Screen(480, 800, bytes(480 * 800 * 3))
        phone.show = phone.keep = lambda *_: None
        phone.complaint = lambda screen, says=(), never=(): ""
        phone.record.add("ended_by_phone", number="1")
        took, _ = hang.hung_up(phone, "ended_by_phone", "1", time.time() - 4, 3, 0)
        with self.assertRaisesRegex(AssertionError, "at most 3"):
            hang.in_time(took + 8, 3)
        with self.assertRaisesRegex(AssertionError, "One press did not end"):
            hang.hung_up(phone, "ended_by_phone", "2", time.time() - 30, 3, 0)

        def ends_later(number):
            hung = lambda: phone.record.add("ended_by_phone", number=number)  # noqa: E731
            threading.Timer(0.8, hung).start()
            return hang.hung_up(phone, "ended_by_phone", number, time.time(), 3, 0)

        self.assertEqual(len(ends_later("3")[1]), 1)
        phone.complaint = lambda screen, says=(), never=(): never and "says 'Call ended'"
        with self.assertRaisesRegex(AssertionError, "the line is open"):
            ends_later("4")
        phone.complaint = lambda screen, says=(), never=(): "does not say 'Ending'"
        for screens in ([], [phone.glance()]):
            with self.assertRaises(AssertionError):
                hang.says_ending(phone, self.approving, "x", screens, "1")

    def test_hangs_cover_what_was_agreed(self):
        cases = hang.cases(HERE / "datasets/hang.json")
        for way in WAYS:
            for call in hang.CALLS:
                for press in hang.PRESSES:
                    self.assertTrue(any((c.kind, c.way, c.call, c.press) ==
                                        ("ending", way, call, press) for c in cases))  # fmt: skip
            others = {c.service for c in cases if (c.kind, c.way) == ("other service", way)}
            self.assertEqual(others, {"data", "location", "ui"})
        idle = {(c.service, c.sharing) for c in cases if c.kind == "idle"}
        self.assertEqual(len(idle), 8)

    def test_a_late_early_text_fails(self):
        phone = SimpleNamespace(measurements={})
        limit = early_sms.ACKNOWLEDGED_WITHIN
        # Pushed, disk open, acknowledged. Counted from the later of the first two.
        for times in ((0, None, limit), (0, 50, 50 + limit), (60, 50, 60 + limit)):
            early_sms.judge(phone, *times)
        for times in ((0, None, limit + 1), (0, 50, 51 + limit), (60, 50, 61 + limit)):
            with self.subTest(times=times), self.assertRaisesRegex(AssertionError, "promised"):
                early_sms.judge(phone, *times)
        with self.assertRaisesRegex(AssertionError, "before the disk was open"):
            early_sms.judge(phone, 0, 50, 49)
        early_sms.judge(phone, 0, 50, 50 + early_sms.AFTER_GIVING_UP, True)
        with self.assertRaisesRegex(AssertionError, "promised"):
            early_sms.judge(phone, 0, 50, 51 + early_sms.AFTER_GIVING_UP, True)

    def test_an_open_disk_is_noticed_even_right_before_the_text_is_taken(self):
        log = self.root / "log"
        log.write_bytes(b"")
        phone = SimpleNamespace(disk_log=log, switch_on=lambda: None)
        flushed = bytes(512) + struct.pack("<QQQQ", 0, 0, FLUSH, 0).ljust(512, b"\0")
        with early_sms.DiskOpened(phone) as disk:
            time.sleep(0.2)
            self.assertIsNone(disk.at)
            log.write_bytes(flushed)
        self.assertLess(time.time() - disk.at, 0.2)

    def test_damage_needs_something_to_damage(self):
        disk = bytearray(8 * 512)
        disk[0:8], disk[512:520] = b"LittleOS", b"\xffREGION1"
        second = damage.TEXTS[damage.SECOND].encode()
        disk[1600:1603], disk[2100 : 2100 + len(second)] = b"Pat", second
        third = damage.TEXTS[damage.THIRD].encode()
        disk[2600 : 2600 + len(third)], disk[3100] = third, 1
        places = {spot: damage.sector_of(bytes(disk), spot) for spot in damage.SPOTS}
        self.assertEqual(places, {"disk header": 0, "region header": 1, "contact": 3,
                                  "message": 4, "last change": 5, "end marker": 6})  # fmt: skip
        with self.assertRaisesRegex(AssertionError, "not on the disk"):
            damage.sector_of(bytes(8 * 512), "contact")


if __name__ == "__main__":
    unittest.main()
