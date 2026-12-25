"""A phone someone can hold: press, touch, look, cut the power and switch on again.

Uses only what a person or a network could see: QMP input events and screen
dumps, the simulator's record, the serial line and QEMU's fault log.
"""

import json
import os
import shutil
import signal
import socket
import subprocess
import tempfile
import threading
import time
from pathlib import Path

from disk import after_power_loss, logged_disk, read_log
from exceptions import ExceptionLog
from screen import Screen

import qemu  # noqa: F401  Adds the simulator to the import path.
from phone import devices, ensure_disk, machine
from server import Simulator

WIDTH, HEIGHT = 480, 800
GREETING = b"Hello, LittleOS kernel!\n"
# QEMU key names for the evdev codes in docs/architecture/virtual-phone.md.
KEYS = {
    **{digit: digit for digit in "0123456789"},
    **{letter: letter for letter in "abcdefghijklmnopqrstuvwxyz"},
    "*": "kp_multiply", "#": "f5", "space": "spc",
    "up": "up", "down": "down", "left": "left", "right": "right",
    "select": "ret", "back": "esc", "delete": "backspace",
    "call": "f1", "end": "f2", "soft left": "f3", "soft right": "f4",
}  # fmt: skip


class Handset:
    """Use as a context manager. The disk and the network outlive the phone's power."""

    def __init__(self, image: Path, results: Path, clock="2026-03-04T05:06:07"):
        self.image, self.results, self.clock = image, results, clock
        self.allowed_service_faults = 0
        self.serial_expected = GREETING
        self.disk, self.disk_log = results / "phone.img", results / "disk.log"
        self.steps = self.boots = 0
        self._guest = self._qmp = self._reader = None
        self._fault = None

    def __enter__(self):
        shutil.rmtree(self.results, ignore_errors=True)
        self.results.mkdir(parents=True)
        self._sockets = Path(tempfile.mkdtemp(prefix="los-"))
        ensure_disk(self.disk)
        self.simulator = Simulator()
        self.modem = self.simulator.modem
        self.record = self.modem.record
        return self

    def __exit__(self, kind, *_):
        try:
            if self._guest and kind is None:
                self.check()
        finally:
            self.cut_power()
            self.simulator.close()
            shutil.rmtree(self._sockets, ignore_errors=True)

    # Power

    def switch_on(self):
        if self._guest:
            raise RuntimeError("The phone is already on")
        self.boots += 1
        self._base = self.disk.read_bytes()
        self._fault = None
        logs = self.results / f"boot-{self.boots}"
        logs.mkdir()
        self._serial = logs / "serial.log"
        # A pipe, because a phone in use logs too much to keep on disk.
        pipe = self._sockets / f"faults-{self.boots}"
        os.mkfifo(pipe)
        self._exceptions = ExceptionLog(
            allowed_service_faults=self.allowed_service_faults
        )
        self._reader = threading.Thread(
            target=self._watch, args=(pipe, logs / "exceptions-tail.log"), daemon=True
        )
        self._reader.start()
        control = self._sockets / f"qmp-{self.boots}"
        command = machine(self.image) + devices(
            None, self.simulator.path, logged_disk(self.disk, self.disk_log)
        )
        command += [
            "-display", "none", "-monitor", "none",
            "-serial", f"file:{str(self._serial).replace(',', ',,')}",
            "-rtc", f"base={self.clock},clock=vm",
            "-d", "int,guest_errors", "-D", str(pipe),
            "-qmp", f"unix:{control},server=on,wait=off",
        ]  # fmt: skip
        with (logs / "qemu.log").open("wb") as errors:
            self._guest = subprocess.Popen(
                command, stdin=subprocess.DEVNULL, stdout=errors, stderr=errors
            )
        try:
            self._connect(control)
        except BaseException:
            self.cut_power()
            raise

    def _connect(self, control):
        deadline = time.monotonic() + 10
        while True:
            link = socket.socket(socket.AF_UNIX)
            link.settimeout(10)
            try:
                link.connect(str(control))
                break
            except OSError:
                link.close()
                if self._guest.poll() is not None or time.monotonic() > deadline:
                    raise AssertionError(
                        f"QEMU did not start, see {self.results}"
                    ) from None
                time.sleep(0.05)
        self._qmp = (link, link.makefile("rw", encoding="utf-8"))
        self._qmp[1].readline()
        self.qmp("qmp_capabilities")

    def cut_power(self):
        """Take the battery out. The guest gets no warning."""
        if self._guest is None:
            return
        self._guest.send_signal(signal.SIGKILL)
        self._guest.wait()
        if self._qmp:
            self._qmp[1].close()
            self._qmp[0].close()
            self._qmp = None
        self._reader.join(10)
        self._guest = None

    def cut_power_losing_unflushed_writes(self, seed: int | None = None) -> int:
        """Cut the power on a disk with a volatile cache. Returns the entries logged."""
        self.cut_power()
        entries = read_log(self.disk_log.read_bytes())
        self.disk.write_bytes(after_power_loss(self._base, entries, seed))
        return len(entries)

    def _watch(self, pipe, tail):
        recent = b""
        with pipe.open("rb", buffering=0) as stream:
            while data := stream.read(1 << 16):
                recent = (recent + data)[-(1 << 16) :]
                if self._fault is None:
                    try:
                        self._exceptions.feed(data)
                    except AssertionError as error:
                        self._fault = str(error)
        tail.write_bytes(recent)

    def check(self):
        """The phone is on, fault free, and printed only its greeting."""
        if self._fault:
            raise AssertionError(self._fault)
        if self._guest is None or self._guest.poll() is not None:
            raise AssertionError("The phone is off")
        output = self._serial.read_bytes()
        if not self.serial_expected.startswith(output):
            raise AssertionError(f"Unexpected serial output {output!r}")

    # Hands

    def qmp(self, command, **arguments):
        stream = self._qmp[1]
        stream.write(json.dumps({"execute": command, "arguments": arguments}) + "\n")
        stream.flush()
        while True:
            line = stream.readline()
            if not line:
                raise AssertionError("QEMU closed its control connection")
            reply = json.loads(line)
            if "error" in reply:
                raise AssertionError(f"{command}: {reply['error']['desc']}")
            if "return" in reply:
                return reply["return"]

    def _input(self, *events):
        self.qmp(
            "input-send-event", events=[{"type": t, "data": data} for t, data in events]
        )

    def press(self, *keys, hold=0.05):
        for key in keys:
            code = {"type": "qcode", "data": KEYS[key]}
            for down in (True, False):
                self._input(("key", {"down": down, "key": code}))
                time.sleep(hold)
        self.check()

    def touch(self, x: int, y: int, hold=0.05):
        """Tap a pixel. The tablet reports positions from 0 to 32767."""
        if not (0 <= x < WIDTH and 0 <= y < HEIGHT):
            raise ValueError("Outside the screen")
        place = [
            ("abs", {"axis": "x", "value": round(x * 0x7FFF / (WIDTH - 1))}),
            ("abs", {"axis": "y", "value": round(y * 0x7FFF / (HEIGHT - 1))}),
        ]
        self._input(*place, ("btn", {"down": True, "button": "left"}))
        time.sleep(hold)
        self._input(("btn", {"down": False, "button": "left"}))
        time.sleep(hold)
        self.check()

    # Eyes

    def glance(self) -> Screen:
        """The screen this instant, possibly half drawn."""
        path = self._sockets / "screen.ppm"
        self.qmp("screendump", filename=str(path))
        return Screen.from_ppm(path.read_bytes())

    def settled(self, ignore=(), still_for=0.3, timeout=10.0) -> Screen:
        """The screen once it has stopped changing outside the ignored regions."""
        deadline = time.monotonic() + timeout
        last, since = None, 0.0
        while True:
            self.check()
            screen = self.glance().without(ignore) if ignore else self.glance()
            now = time.monotonic()
            if last is None or screen != last:
                last, since = screen, now
            elif now - since >= still_for:
                return screen
            if now > deadline:
                raise AssertionError(f"The screen was still changing after {timeout} s")
            time.sleep(0.05)

    def changed_from(self, before: Screen, ignore=(), timeout=5.0) -> Screen:
        """Wait for a different, settled screen."""
        deadline = time.monotonic() + timeout
        before = before.without(ignore)
        while time.monotonic() < deadline:
            screen = self.settled(ignore)
            if screen.without(ignore) != before:
                return screen
            time.sleep(0.05)
        raise AssertionError(f"The screen did not change within {timeout} s")

    def show(self, step: str, ignore=()) -> Screen:
        """Settle, save a numbered picture for people, and return the screen."""
        self.steps += 1
        name = "".join(c if c.isalnum() else "-" for c in step.lower()).strip("-")
        try:
            screen = self.settled(ignore)
        except AssertionError:
            if self._qmp and self._guest.poll() is None:
                self._save(f"{name}-failed", self.glance())
            raise
        self._save(name, screen)
        return screen

    def _save(self, name, screen):
        path = self.results / f"{self.steps:02d}-{name[:80]}.png"
        path.write_bytes(screen.png())
