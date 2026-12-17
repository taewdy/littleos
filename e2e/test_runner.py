"""Host-side checks for the tester. No guest code or compiler required."""

import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import qemu
from cases import given_machines
from scenarios.boot import then_check_console


class BootContract(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.dataset = self.root / "cases.json"
        self.serial = self.root / "serial.log"
        self.faults = self.root / "exceptions.log"
        self.serial.write_bytes(b"ok\n")
        self.faults.write_bytes(b"")
        self.vm = Mock()
        self.vm.poll.return_value = None

    def test_cartesian_product(self):
        cases = given_machines(Path(__file__).parent / "datasets/boot.json")
        self.assertCountEqual(
            [(c.cpu, c.memory_mib) for c in cases],
            [
                ("cortex-a53", 128),
                ("cortex-a57", 128),
                ("cortex-a53", 256),
                ("cortex-a57", 256),
            ],
        )

    def test_alternate_dataset_controls_expectations(self):
        self.dataset.write_text(
            json.dumps(
                {"cpus": ["cortex-a53"], "memory_mib": [192], "expected_serial": "ok\n"}
            )
        )
        (case,) = given_machines(self.dataset)
        self.assertEqual(
            (case.cpu, case.memory_mib, case.expected), ("cortex-a53", 192, b"ok\n")
        )

    def test_invalid_datasets_fail_closed(self):
        for override in [
            {"cpus": []},
            {"memory_mib": []},
            {"memory_mib": [True]},
            {"cpus": ["../escape"]},
            {"expected_serial": ""},
            {"typo": 1},
        ]:
            with self.subTest(override=override), self.assertRaises(ValueError):
                data = {
                    "cpus": ["cortex-a57"],
                    "memory_mib": [128],
                    "expected_serial": "ok\n",
                }
                self.dataset.write_text(json.dumps({**data, **override}))
                given_machines(self.dataset)

    def observe(self):
        qemu.observe(self.vm, self.root, b"ok\n", then_check_console)

    def test_invalid_serial_output(self):
        for output in [b"ok!", b"ok\nok\n", b"panic", b"ok\n\0"]:
            with self.subTest(output=output), self.assertRaises(AssertionError):
                then_check_console(output, b"ok\n")

    def test_exit_or_fault_after_greeting(self):
        self.vm.poll.return_value = 0
        with self.assertRaisesRegex(AssertionError, "exited"):
            self.observe()
        self.vm.poll.return_value = None
        self.faults.write_bytes(b"guest fault")
        with self.assertRaisesRegex(AssertionError, "fault"):
            self.observe()

    def test_silence_or_incomplete_line_times_out(self):
        for output in [b"", b"ok"]:
            self.serial.write_bytes(output)
            with (
                self.subTest(output=output),
                patch("time.monotonic", side_effect=[0, 1, 11]),
                patch("time.sleep"),
                self.assertRaisesRegex(AssertionError, "Timed out"),
            ):
                self.observe()

    def test_delayed_duplicate_is_rejected(self):
        with (
            patch(
                "time.sleep", side_effect=lambda _: self.serial.write_bytes(b"ok\nok\n")
            ),
            self.assertRaisesRegex(AssertionError, "serial"),
        ):
            self.observe()
