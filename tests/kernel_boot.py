"""Build the kernel images and check them in QEMU.

1. The normal image goes to the independent black-box tester in e2e/, and its
   exception log is checked here: only interrupts and system calls may appear.
2. The self-test image runs hostile programs that report over serial.
3. Images with a deliberate kernel fault must print one diagnostic and stop.
"""

import re
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from build import build  # noqa: E402

GREETING = b"Hello, LittleOS kernel!\n"
RESULTS = ROOT / "target/kernel/qemu"


def run(image, name, until, seconds, memory=128, cpu="cortex-a57"):
    """Boot until `until(serial)` holds. Return serial, the trace and CPU seconds."""
    logs = RESULTS / name
    logs.mkdir(parents=True, exist_ok=True)
    trace = logs / "exceptions.log"
    trace.write_bytes(b"")
    command = (
        f"qemu-system-aarch64 -machine virt-11.1 -accel tcg -smp 1 -cpu {cpu} "
        f"-m {memory}M -nodefaults -display none -monitor none -serial stdio "
        "-nic none -no-reboot -global virtio-mmio.force-legacy=false "
        "-d int,guest_errors -D exceptions.log -device"
    ).split()
    escaped = str(image).replace(",", ",,")
    command.append(f"loader,file={escaped},cpu-num=0")
    serial = logs / "serial.log"
    with serial.open("wb") as out, (logs / "qemu.log").open("wb") as errors:
        vm = subprocess.Popen(
            command, cwd=logs, stdin=subprocess.DEVNULL, stdout=out, stderr=errors
        )
        try:
            deadline = time.monotonic() + seconds
            while not until(serial.read_bytes()):
                if vm.poll() is not None:
                    raise AssertionError(f"{name}: QEMU exited with {vm.returncode}")
                if time.monotonic() > deadline:
                    raise AssertionError(
                        f"{name}: timed out, serial ends {serial.read_bytes()[-600:]!r}"
                    )
                time.sleep(0.05)
            # Anything more it has to say, and how busy it is when idle.
            before = cpu_seconds(vm.pid)
            time.sleep(2)
            if vm.poll() is not None:
                raise AssertionError(f"{name}: QEMU exited with {vm.returncode}")
            busy = cpu_seconds(vm.pid) - before
        finally:
            vm.kill()
            vm.wait()
    return serial.read_bytes(), trace.read_text(errors="replace"), busy


def cpu_seconds(pid):
    text = subprocess.check_output(["ps", "-o", "time=", "-p", str(pid)], text=True)
    seconds = 0.0
    for part in text.strip().replace("-", ":").split(":"):
        seconds = seconds * 60 + float(part)
    return seconds


def guest_errors(trace):
    """Lines QEMU printed that do not belong to its exception reports."""
    report = re.compile(
        r"Taking exception |\.\.\.|Exception return from |^$|"
        r"(AArch64|AArch32) (EL|exception)"
    )
    return [line for line in trace.splitlines() if not report.match(line)]


def check_normal(image):
    for memory in (128, 256, 1024):
        serial, trace, busy = run(
            image, f"normal-{memory}", lambda s: s == GREETING, 15, memory
        )
        assert serial == GREETING, serial
        taken = set(re.findall(r"Taking exception \d+ \[([^\]]+)\]", trace))
        assert taken <= {"SVC", "IRQ"}, taken
        assert not guest_errors(trace), guest_errors(trace)[:5]
        # Every service is asleep, so the emulated CPU must be too.
        assert busy < 0.5, f"idle guest used {busy:.2f} s of CPU in 2 s"
        print(f"PASS normal image, {memory} MiB, idle CPU {busy / 2:.0%}")


def expected_tests():
    source = (ROOT / "programs/selftest/src/lib.rs").read_text()
    table = source[source.index("UI_CASES") : source.index("];")]
    names = re.findall(r'^\s*\("([a-z-]+)"', table, re.M)
    assert len(names) > 20
    return ["init-limits", *names, "churn", "runaway-preempted", "init-restarted"]


def check_selftest(image):
    for cpu in ("cortex-a53", "cortex-a57"):
        serial, trace, _ = run(
            image, f"selftest-{cpu}", lambda s: b"tests done" in s, 120, cpu=cpu
        )
        lines = serial.decode(errors="replace").splitlines()
        results = [line for line in lines if line.startswith("test ")]
        wanted = [f"test {name} ok" for name in expected_tests()]
        details = "\n".join(line for line in lines if not line.startswith("user"))
        assert results == wanted, details
        assert not guest_errors(trace), guest_errors(trace)[:5]
        print(f"PASS self-test image, {cpu}, {len(results)} tests")


def check_probe(feature, image, pattern):
    serial, _, _ = run(image, feature, lambda s: s.count(b"\n") >= 2, 15)
    lines = serial.decode().splitlines()
    assert len(lines) == 2 and lines[0] + "\n" == GREETING.decode(), lines
    assert re.fullmatch(pattern, lines[1]), lines[1]
    print(f"PASS {feature}: {lines[1]}")


def main():
    image = build()
    check_normal(image)
    check_selftest(build(selftest=True, features=["trace"]))
    fault = r"Kernel fault: synchronous from EL1 esr={} elr=0x\w+ far=0x\w+"
    check_probe("probe-stack", build(features=["probe-stack"]), fault.format("0x960000\\w\\w"))
    check_probe("probe-text", build(features=["probe-text"]), fault.format("0x9600004f"))
    return subprocess.call([sys.executable, ROOT / "e2e/run.py", "--image", image])


if __name__ == "__main__":
    raise SystemExit(main())
