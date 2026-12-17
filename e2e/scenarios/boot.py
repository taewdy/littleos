"""RFC-0001: A cold boot announces the kernel once and stays up."""

from dataclasses import dataclass
from pathlib import Path

from qemu import boot


@dataclass(frozen=True)
class Case:
    cpu: str
    memory_mib: int
    expected: bytes


def given_machines(dataset: Path) -> list[Case]:
    """Expand every machine in the supplied dataset."""
    return [Case("cortex-a57", 128, b"Hello, LittleOS kernel!\n")]  # STUB


def then_check_console(output: bytes, expected: bytes) -> None:
    """Allow only a prefix of the exact expected output while booting."""
    # STUB: reject extra, repeated and different bytes.


def scenario(image: Path, case: Case, logs: Path) -> None:
    """When the image boots, then check serial output, faults and liveness."""
    boot(image, case.cpu, case.memory_mib, logs, case.expected, then_check_console)  # STUB
