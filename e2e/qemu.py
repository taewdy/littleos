"""Black-box QEMU driver. Only the supplied image and external outputs are used."""

import subprocess
import sys
import time
from contextlib import contextmanager
from pathlib import Path

from exceptions import ExceptionLog

# The simulator supplies the phone's devices and the other end of its modem.
sys.path.append(str(Path(__file__).resolve().parent.parent / "sim"))


@contextmanager
def boot(image, cpu, memory_mib, logs, extra=()):
    """Launch a fresh board and always release it after observation."""
    logs.mkdir(parents=True, exist_ok=True)
    # QEMU uses commas as option separators, even in an argv element.
    filename = str(image.resolve()).replace(",", ",,")
    cmd = [
        "qemu-system-aarch64",
        "-machine",
        "virt-11.1",
        "-cpu",
        cpu,
        "-accel",
        "tcg",
        "-smp",
        "1",
        "-m",
        f"{memory_mib}M",
        "-nodefaults",
        "-display",
        "none",
        "-monitor",
        "none",
        "-serial",
        "stdio",
        "-nic",
        "none",
        "-no-reboot",
        "-d",
        "int,guest_errors",
        "-D",
        "exceptions.log",
        "-device",
        f"loader,file={filename},cpu-num=0",
        *extra,
    ]
    (logs / "exceptions.log").write_bytes(b"")
    with (
        (logs / "serial.log").open("wb") as serial,
        (logs / "qemu.log").open("wb") as stderr,
        subprocess.Popen(
            cmd, cwd=logs, stdout=serial, stderr=stderr, stdin=subprocess.DEVNULL
        ) as vm,
    ):
        try:
            yield vm
        finally:
            vm.terminate()
            try:
                vm.wait(timeout=3)
            except subprocess.TimeoutExpired:
                vm.kill()


def observe(vm, logs, expected, check):
    """Require complete output and two seconds of continued liveness within ten seconds."""
    deadline = time.monotonic() + 10
    received = None
    exceptions = ExceptionLog(logs / "exceptions.log")
    while time.monotonic() < deadline:
        if vm.poll() is not None:
            raise AssertionError(f"QEMU exited early with status {vm.returncode}")
        exceptions.check()
        with (logs / "serial.log").open("rb") as stream:
            output = stream.read(len(expected) + 1)
        check(output, expected)
        if output == expected:
            if received is None:
                received = time.monotonic()
            elif time.monotonic() - received >= 2:
                return
        time.sleep(0.05)
    raise AssertionError(f"Timed out waiting for {expected!r}")
