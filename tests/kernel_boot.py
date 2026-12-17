"""RFC-0001: boot only the LittleOS ELF on an emulated ARM64 CPU."""

import subprocess
import time
from pathlib import Path

KERNEL = Path(__file__).resolve().parents[1] / "kernel"
TARGET = "aarch64-unknown-none-softfloat"
OUT = KERNEL / "target"
ELF = Path(TARGET) / "release/littleos-kernel"
SERIAL = OUT / "serial.log"
FAULTS = OUT / "exceptions.log"
EXPECTED = b"Hello, LittleOS kernel!\n"


def check_boot(vm):
    """Reject silent hangs, exceptions, incomplete output and repeated boots."""
    deadline = time.monotonic() + 10
    received = None
    while time.monotonic() < deadline:
        if vm.poll() is not None:
            raise SystemExit(f"QEMU exited early with status {vm.returncode}")
        if FAULTS.stat().st_size:
            raise SystemExit(f"Guest exception or invalid access, see {FAULTS}")
        with SERIAL.open("rb") as log:
            output = log.read(len(EXPECTED) + 1)
        if not EXPECTED.startswith(output):
            raise SystemExit(f"Unexpected serial output: {output!r}")
        if output == EXPECTED:
            if received is None:
                received = time.monotonic()
            elif time.monotonic() - received >= 2:
                print(f"PASS: {output.decode().strip()} (one line, no exceptions)")
                return
        time.sleep(0.05)
    raise SystemExit(f"Timed out waiting for a complete greeting, see {SERIAL}")


def main():
    subprocess.run(
        ["cargo", "build", "--locked", "--target", TARGET, "--release", "--target-dir", OUT],
        cwd=KERNEL, check=True,
    )
    cmd = [
        "qemu-system-aarch64", "-machine", "virt-11.1", "-cpu", "cortex-a57",
        "-accel", "tcg", "-smp", "1", "-m", "128M", "-nodefaults",
        "-display", "none", "-monitor", "none", "-serial", "stdio", "-nic", "none",
        "-no-reboot", "-d", "int,guest_errors", "-D", FAULTS.name,
        "-device", f"loader,file={ELF},cpu-num=0",
    ]
    FAULTS.write_bytes(b"")
    with SERIAL.open("wb") as log, subprocess.Popen(
        cmd, cwd=OUT, stdout=log, stdin=subprocess.DEVNULL,
    ) as vm:
        try:
            check_boot(vm)
        finally:
            vm.terminate()
            try:
                vm.wait(timeout=3)
            except subprocess.TimeoutExpired:
                vm.kill()


if __name__ == "__main__":
    main()
