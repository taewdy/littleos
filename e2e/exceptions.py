"""Decide whether QEMU's `-d int,guest_errors` log shows a healthy guest.

The format is from arm_log_exception and arm_cpu_do_interrupt in
target/arm/helper.c and the exception return helper in
target/arm/tcg/helper-a64.c at QEMU v11.1.4, and was compared with real output.
Anything not listed here is a failure, including lines QEMU may add later.
"""

import re
import time
from collections import deque
from pathlib import Path

HEX = "0x[0-9a-f]+"


def _entry(name, source, syndrome, far=False):
    lines = [
        name,
        rf"\.\.\.from EL{source} to EL1",
        rf"\.\.\.with ESR {syndrome}",
        *([rf"\.\.\.with FAR {HEX}"] if far else []),
        rf"\.\.\.with SPSR {HEX}",
        rf"\.\.\.with ELR {HEX}",
        rf"\.\.\.to EL1 PC {HEX} PSTATE {HEX}",
    ]
    return [re.compile(line.encode()) for line in lines]


# An IRQ leaves ESR alone, so its value there is stale and means nothing.
IRQ = _entry(r"Taking exception 5 \[IRQ\] on CPU 0", "[01]", f"{HEX}/{HEX}")
# Exactly `svc #0` from EL0, as crates/abi documents for system calls.
SVC = _entry(r"Taking exception 2 \[SVC\] on CPU 0", "0", "0x15/0x56000000")
RETURN = [re.compile(rb"Exception return from AArch64 EL1 to AArch64 EL[01] PC 0x[0-9a-f]+")]
# Used only by service crash scenarios, and only from EL0.
SERVICE_FAULTS = [
    _entry(r"Taking exception 1 \[Undefined Instruction\] on CPU 0", "0", f"0x(?:0|18)/{HEX}"),
    _entry(r"Taking exception 3 \[Prefetch Abort\] on CPU 0", "0", f"0x20/{HEX}", True),
    _entry(r"Taking exception 4 \[Data Abort\] on CPU 0", "0", f"0x24/{HEX}", True),
]  # fmt: skip
MAX_LINE = 4096
# Where a program was when an interrupt stopped it. "ELR" in the log.
PLACE = re.compile(rb"\.\.\.with ELR (0x[0-9a-f]+)")
FROM_EL0 = b"...from EL0 to EL1"


def _whole(entry):
    return b"".join(line.pattern + rb"\n" for line in entry)


# One complete ordinary entry. Busy phones log hundreds of thousands of lines a second.
ORDINARY = re.compile(
    b"(?P<irq>" + _whole(IRQ) + b")|(?P<svc>" + _whole(SVC) + b")|" + _whole(RETURN)
)


class ExceptionLog:
    """Reads a growing log. Call check() often; it raises on the first bad line."""

    def __init__(self, path: Path | None = None, allowed_service_faults: int = 0):
        self.path = path
        self.allowed_service_faults = allowed_service_faults
        self.interrupts = self.system_calls = self.service_faults = 0
        self._offset = 0
        self._partial = b""
        self._expected = []
        # (time, address) of the latest programs that an interrupt stopped.
        self.interrupted = deque(maxlen=5000)
        self._irq = self._in_program = False

    def check(self):
        with self.path.open("rb") as stream:
            stream.seek(self._offset)
            data = stream.read()
        self._offset += len(data)
        self.feed(data)

    def feed(self, data: bytes):
        data, at = self._partial + data, 0
        while True:
            if not self._expected and (entry := ORDINARY.match(data, at)):
                if entry["irq"] is not None:
                    self.interrupts += 1
                    if FROM_EL0 in entry["irq"]:
                        self._stopped_at(PLACE.search(entry["irq"]))
                self.system_calls += entry["svc"] is not None
                at = entry.end()
                continue
            end = data.find(b"\n", at)
            if end < 0:
                break
            self._line(data[at:end])
            at = end + 1
        self._partial = data[at:]
        if len(self._partial) > MAX_LINE:
            self._fail(self._partial)

    def _line(self, line):
        if self._expected:
            if not self._expected[0].fullmatch(line):
                self._fail(line)
            self._expected = self._expected[1:]
            # An entry that came in two pieces.
            if line == FROM_EL0:
                self._in_program = self._irq
            elif self._in_program and (place := PLACE.fullmatch(line)):
                self._stopped_at(place)
                self._in_program = False
            return
        self._irq = bool(IRQ[0].fullmatch(line))
        if RETURN[0].fullmatch(line):
            return
        if IRQ[0].fullmatch(line):
            self.interrupts += 1
            self._expected = IRQ[1:]
            return
        if SVC[0].fullmatch(line):
            self.system_calls += 1
            self._expected = SVC[1:]
            return
        for fault in SERVICE_FAULTS:
            if (
                fault[0].fullmatch(line)
                and self.service_faults < self.allowed_service_faults
            ):
                self.service_faults += 1
                self._expected = fault[1:]
                return
        self._fail(line)

    def _stopped_at(self, place):
        self.interrupted.append((time.time(), int(place[1], 16)))

    def _fail(self, line):
        text = line[:200].decode(errors="replace")
        raise AssertionError(f"Guest fault or invalid access: {text}")
