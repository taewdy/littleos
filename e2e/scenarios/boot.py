"""RFC-0001: A cold boot announces the kernel once and stays up."""

from pathlib import Path

from cases import Case
from qemu import boot, observe


def scenario(image: Path, case: Case, logs: Path) -> None:
    """Given a fresh machine with the selected CPU and RAM
    When QEMU boots the supplied ELF directly
    Then the exact serial line appears once and the guest stays up without faults.
    """
    with boot(image, case.cpu, case.memory_mib, logs) as guest:
        observe(guest, logs, case.expected, then_check_console)


def then_check_console(output: bytes, expected: bytes) -> None:
    """Then each observed prefix must match, with no extra bytes."""
    if not expected.startswith(output):
        raise AssertionError(
            f"Unexpected serial output {output!r}, expected {expected!r}"
        )
