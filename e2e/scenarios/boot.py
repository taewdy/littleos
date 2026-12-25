"""RFC-0001: A cold boot announces the kernel once and stays up."""

from contextlib import contextmanager, nullcontext
from pathlib import Path

from cases import Case
from qemu import boot, observe


def scenario(image: Path, case: Case, logs: Path) -> None:
    """Given a fresh machine with the selected CPU and RAM
    When QEMU boots the supplied ELF directly
    Then the exact serial line appears once and the guest stays up, taking no
    exceptions other than interrupts and system calls.
    """
    with (
        phone_devices(logs) if case.phone_devices else nullcontext([]) as extra,
        boot(image, case.cpu, case.memory_mib, logs, extra) as guest,
    ):
        observe(guest, logs, case.expected, then_check_console)


@contextmanager
def phone_devices(logs: Path):
    """Given a blank disk and a simulated modem as well as display and input."""
    from phone import devices, ensure_disk
    from server import Simulator

    disk = logs / "phone.img"
    disk.unlink(missing_ok=True)
    ensure_disk(disk)
    with Simulator() as simulator:
        yield devices(disk, simulator.path)


def then_check_console(output: bytes, expected: bytes) -> None:
    """Then each observed prefix must match, with no extra bytes."""
    if not expected.startswith(output):
        raise AssertionError(
            f"Unexpected serial output {output!r}, expected {expected!r}"
        )
