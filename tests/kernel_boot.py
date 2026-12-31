"""Build the kernel images and check them in QEMU.

1. The normal image goes to the independent black-box tester in e2e/, and its
   exception log is checked here: only interrupts and system calls may appear.
2. The self-test image runs hostile programs that report over serial.
3. The device image checks disk, modem port, display and input from EL0, with
   this script as the outside world.
4. The crash-test image must crash or hang each service on request, and start
   it again. With the disk silent, one hangs in the middle of a disk request.
5. The fault image disturbs the disk and display underneath their drivers. The
   rest of the phone must keep running, and the devices must come back.
6. Images with a deliberate kernel fault must print one diagnostic and stop.
"""

import json
import random
import re
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from build import build  # noqa: E402

# CPU seconds an idle guest may use in two. Measured at 0.00 to 0.01, even on a
# heavily loaded machine, in steps of 0.01.
IDLE_LIMIT = 0.05
GREETING = b"Hello, LittleOS kernel!\n"
RESULTS = ROOT / "target/kernel/qemu"


class Machine:
    """One QEMU process, killed on exit."""

    def __init__(self, image, name, memory=128, cpu="cortex-a57", devices=()):
        self.name = name
        self.logs = RESULTS / name
        self.logs.mkdir(parents=True, exist_ok=True)
        (self.logs / "exceptions.log").write_bytes(b"")
        command = (
            f"qemu-system-aarch64 -machine virt-11.1 -accel tcg -smp 1 -cpu {cpu} "
            f"-m {memory}M -nodefaults -display none -monitor none -serial stdio "
            "-nic none -no-reboot -global virtio-mmio.force-legacy=false "
            "-d int,guest_errors -D exceptions.log -device"
        ).split()
        escaped = str(image).replace(",", ",,")
        command += [f"loader,file={escaped},cpu-num=0", *devices]
        with (
            (self.logs / "serial.log").open("wb") as out,
            (self.logs / "qemu.log").open("wb") as errors,
        ):
            self.vm = subprocess.Popen(
                command,
                cwd=self.logs,
                stdin=subprocess.PIPE,
                stdout=out,
                stderr=errors,
            )

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.vm.kill()
        self.vm.wait()

    def serial(self):
        return (self.logs / "serial.log").read_bytes()

    def trace(self):
        return (self.logs / "exceptions.log").read_text(errors="replace")

    def check_alive(self):
        if self.vm.poll() is not None:
            raise AssertionError(f"{self.name}: QEMU exited with {self.vm.returncode}")

    def wait(self, until, seconds, what="output"):
        deadline = time.monotonic() + seconds
        while not until(self.serial()):
            self.check_alive()
            if time.monotonic() > deadline:
                raise AssertionError(
                    f"{self.name}: no {what}, serial ends {self.serial()[-900:]!r}"
                )
            time.sleep(0.05)

    def idle(self):
        """CPU seconds used in two seconds of waiting, once things settle."""
        time.sleep(2)
        before = cpu_seconds(self.vm.pid)
        time.sleep(2)
        self.check_alive()
        return cpu_seconds(self.vm.pid) - before


def run(image, name, until, seconds, memory=128, cpu="cortex-a57"):
    """Boot until `until(serial)` holds. Return serial, the trace and CPU seconds."""
    with Machine(image, name, memory, cpu) as machine:
        machine.wait(until, seconds)
        busy = machine.idle()
    return machine.serial(), machine.trace(), busy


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
        assert busy < IDLE_LIMIT, f"idle guest used {busy:.2f} s of CPU in 2 s"
        print(f"PASS normal image, {memory} MiB, idle CPU {busy / 2:.1%}")


def expected_tests():
    source = (ROOT / "programs/selftest/src/lib.rs").read_text()
    table = source[source.index("UI_CASES") : source.index("];")]
    names = re.findall(r'^\s*\("([a-z-]+)"', table, re.M)
    assert len(names) > 20
    return ["init-limits", *names, "churn", "runaway-preempted",
            "runaway-1-ended", "runaway-2-ended", "init-restarted"]  # fmt: skip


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


def connect(path):
    deadline = time.monotonic() + 10
    while True:
        link = socket.socket(socket.AF_UNIX)
        try:
            link.connect(str(path))
            link.settimeout(30)
            return link
        except OSError:
            link.close()
            if time.monotonic() > deadline:
                raise
            time.sleep(0.05)


class Control:
    """QEMU machine protocol client."""

    def __init__(self, path):
        self.stream = connect(path).makefile("rw")
        self.stream.readline()
        self.send("qmp_capabilities")

    def send(self, command, **arguments):
        self.write(command, **arguments)
        self.stream.flush()
        self.finish()

    def write(self, command, **arguments):
        """Queue a command. Each needs one `finish` later."""
        self.stream.write(json.dumps({"execute": command, "arguments": arguments}))

    def finish(self):
        while True:
            answer = json.loads(self.stream.readline())
            if "error" in answer:
                raise AssertionError(answer)
            if "return" in answer:
                return

    def key(self, name, down):
        key = {"type": "qcode", "data": name}
        event = {"type": "key", "data": {"down": down, "key": key}}
        self.send("input-send-event", events=[event])

    def touch(self, x, y, down):
        self.send("input-send-event", events=self.touch_events(x, y, down))

    @staticmethod
    def touch_events(x, y, down):
        axes = [
            {"type": "abs", "data": {"axis": axis, "value": value}}
            for axis, value in (("x", x), ("y", y))
        ]
        button = {"type": "btn", "data": {"down": down, "button": "left"}}
        return [*axes, button]


def check_echo(path, seed):
    """Bytes come back inverted, in order and complete, under back pressure."""
    data = random.Random(seed).randbytes(300_000)
    with connect(path) as link:
        sender = threading.Thread(target=link.sendall, args=(data,))
        sender.start()
        received = bytearray()
        while len(received) < len(data):
            part = link.recv(65536)
            assert part, "modem link closed"
            received += part
        sender.join()
    assert bytes(b ^ 0xFF for b in received) == data


def hang_up_mid_transfer(path):
    """Send without reading the echo until everything is full, then vanish."""
    with connect(path) as link:
        link.settimeout(0.3)
        try:
            while True:
                link.sendall(bytes(4096))
        except TimeoutError:
            pass


def check_input_flood(control, machine, modem):
    """Far more events than fit while Ui is busy: the end state must be right."""
    control.key("a", True)
    machine.wait(lambda s: b"input 1 30 1" in s, 20, "key")
    start = len(machine.serial())
    control.key("f12", True)
    machine.wait(lambda s: b"input 1 88 1" in s[start:], 20, "pause")
    control.touch(5, 5, True)
    # Batches fit in the device's own buffers, which QEMU does not wait for.
    for _ in range(20):
        for n in range(40):
            events = control.touch_events(n * 7, n * 11, True)
            control.write("input-send-event", events=events)
        control.stream.flush()
        for _ in range(40):
            control.finish()
        time.sleep(0.02)
    control.touch(16384, 16384, False)
    control.key("a", False)
    control.key("f12", False)
    with connect(modem) as link:
        link.sendall(b"!")
        assert link.recv(1) == bytes([0xFF ^ ord("!")])
    machine.wait(lambda s: s[start:].count(b"input 1 88 0") == 1, 30, "catch-up")
    lines = machine.serial()[start:].decode().splitlines()
    got = [line[6:].split() for line in lines if line.startswith("input ")]
    assert len(got) < 2400, "nothing was dropped, so nothing was tested"
    last = {(kind, code): value for kind, code, value in got}
    wanted = {("1", "30"): "0", ("1", "272"): "0", ("3", "0"): "240", ("3", "1"): "400"}
    assert wanted.items() <= last.items(), last


def check_picture(path, box=True):
    header = b"P6\n480 800\n255\n"
    picture = path.read_bytes()
    assert picture.startswith(header), picture[:20]
    pixels = picture[len(header) :]
    wanted = bytearray()
    for y in range(800):
        for x in range(480):
            inside = box and 100 <= x < 150 and 200 <= y < 260
            wanted += b"\xff\xff\xff" if inside else bytes((x // 2, y // 4, 0x55))
    assert pixels == bytes(wanted), "screen differs from what was drawn"


def check_devices(image):
    with tempfile.TemporaryDirectory(prefix="los") as scratch:
        scratch = Path(scratch)
        disk = scratch / "disk.img"
        disk.write_bytes(b"".join(bytes([n * 7 & 255]) * 512 for n in range(2048)))
        devices = [
            *("-drive", f"if=none,id=disk,format=raw,file={disk}"),
            *("-device", "virtio-blk-device,drive=disk"),
            *("-device", "virtio-serial-device"),
            *("-chardev", f"socket,id=modem,path={scratch}/modem,server=on,wait=off"),
            *("-device", "virtserialport,chardev=modem,name=littleos.modem"),
            *("-device", "virtio-gpu-device,xres=480,yres=800"),
            *("-device", "virtio-keyboard-device", "-device", "virtio-tablet-device"),
            *("-qmp", f"unix:{scratch}/qmp,server=on,wait=off"),
        ]
        with Machine(image, "devices", devices=devices) as machine:

            def seen(count, text):
                machine.wait(lambda s: s.count(text) >= count, 20, text)

            seen(1, b"test block ok")
            print("PASS block: read, write, flush and range checks")

            for life in (1, 2, 3):
                # Phone crashes when the link drops, and a new one serves the next.
                check_echo(scratch / "modem", life)
                seen(life, b"port down")
            print("PASS port: 3 x 300 kB echoed, across restarts of its owner")

            used = 3
            # init waits longer after every crash. A hang-up before the fourth
            # phone runs would find nobody sending.
            seen(4, b"user start: program=2")
            for count in range(1, 13):
                hang_up_mid_transfer(scratch / "modem")
                seen(2 * count - 1, b"port ended")
                used += 1
                # QEMU 11.1.4 itself then holds back all guest output until the
                # next close: flush_buf in hw/char/virtio-console.c sets the
                # throttle again after the close event cleared it.
                with connect(scratch / "modem") as link:
                    link.sendall(b"?")
                    used += 1
                    seen(used, b"port in use")
                seen(2 * count, b"port ended")
            left = re.findall(rb"port ended, (\d+) left", machine.serial())
            # Every other session ended with the guest stuck sending.
            assert len(left) == 24 and all(int(n) > 0 for n in left[::2]), left
            check_echo(scratch / "modem", 4)
            print("PASS port: works after 12 hang-ups, which lost no received bytes")

            control = Control(scratch / "qmp")
            for life in (1, 2):
                seen(life, b"painted")
                control.send("screendump", filename=str(scratch / "screen.ppm"))
                check_picture(scratch / "screen.ppm")
                start = len(machine.serial())
                control.key("ret", True)
                control.key("ret", False)
                # Halfway across a 0..32767 axis is halfway across the screen.
                control.touch(16384, 32767, True)
                control.touch(0, 0, False)
                seen(life, b"input 1 28 0")
                seen(life, b"input 1 272 0")
                control.key("esc", True)
                seen(life, b"panic at selftest/src/bin/devices_ui.rs")
                control.key("esc", False)
                lines = machine.serial()[start:].decode().splitlines()
                got = [line[6:] for line in lines if line.startswith("input ")]
                # On its restart the second life may still see Esc go up.
                got = [e for e in got if e not in ("0 0 0", "1 1 0")]
                # Order is defined within a device, not between the two.
                touch = [e for e in got if e.startswith("3 ") or e[2:5] == "272"]
                keys = [e for e in got if e not in touch]
                assert keys == ["1 28 1", "1 28 0", "1 1 1"], got
                wanted = "3 0 240,3 1 799,1 272 1,3 0 0,3 1 0,1 272 0"
                assert touch == wanted.split(","), got
            print("PASS display and input: exact pixels and events, across a restart")
            seen(3, b"painted")
            check_input_flood(control, machine, scratch / "modem")
            print("PASS input: no key stuck and latest position known after a flood")
            busy = machine.idle()
            assert busy < IDLE_LIMIT, f"idle guest used {busy:.2f} s of CPU in 2 s"
        assert not guest_errors(machine.trace()), guest_errors(machine.trace())[:5]
        assert b"FAILED" not in machine.serial()
        # What the guest wrote is in the file, and nothing around it changed.
        stored = disk.read_bytes()
        for n in range(2048):
            sector = stored[n * 512 : n * 512 + 512]
            i = (n - 1000) * 512
            if 1000 <= n < 1128:
                wanted = bytes((j * 31 + j // 512) & 255 for j in range(i, i + 512))
            else:
                wanted = bytes([n * 7 & 255]) * 512
            assert sector == wanted, f"disk sector {n}"
        print("PASS disk image holds exactly what was written")


def check_crash(image):
    """Each byte must cause one EL0 instruction abort, and nothing else."""
    with Machine(image, "crash") as machine:
        machine.wait(lambda s: s == GREETING, 15)
        # The first byte arrives before the services have necessarily started.
        for count, byte in enumerate(b"1234x11442233", 1):
            machine.vm.stdin.write(bytes([byte]))
            machine.vm.stdin.flush()
            time.sleep(1.5)
            expected = count - (count >= 5)
            aborts = machine.trace().count("[Prefetch Abort]")
            assert aborts == expected, f"{aborts} aborts after {count} bytes"
        # The others make a service loop, which is no fault.
        machine.vm.stdin.write(b"5678")
        machine.vm.stdin.flush()
        time.sleep(sum(TURN_LIMITS.values()) + 5)
        assert machine.trace().count("[Prefetch Abort]") == expected
        assert machine.idle() < IDLE_LIMIT, "something still loops"
    taken = re.findall(r"Taking exception \d+ \[([^\]]+)\] on CPU 0\n(.*)", machine.trace())
    kinds = {kind for kind, _ in taken}
    # An idle guest may take every interrupt while it sleeps, without a trap.
    assert kinds | {"IRQ"} == {"SVC", "IRQ", "Prefetch Abort"}, set(taken)
    assert {origin for _, origin in taken} == {"...from EL0 to EL1"}, set(taken)
    assert not guest_errors(machine.trace()), guest_errors(machine.trace())[:5]
    assert machine.serial() == GREETING, machine.serial()
    print("PASS crash-test image: 12 crashes, 12 restarts, 4 loops, serial unchanged")


def limits():
    """Seconds of CPU time each service may use, from the manifest."""
    source = (ROOT / "crates/abi/src/manifest.rs").read_text()
    table = source[source.index("pub const fn manifest") :]
    usual = re.search(r"turn_limit: (\d+) \* SECOND", source)[1]
    out = {}
    for name, body in re.findall(r"Program::(\w+) => Manifest \{(.*?)\n        \}", table, re.S):
        own = re.search(r"turn_limit: (\d+) \* SECOND", body)
        out[name] = int(own[1] if own else usual)
    assert list(out) == ["Init", "Data", "Phone", "Location", "Ui"], out
    return {number: out[name] for number, name in enumerate(out) if number}


TURN_LIMITS = limits()


def check_hang(image):
    """A service that loops is ended after its limit and comes back. If it loops
    again at once, it waits twice as long for its next life."""

    def ends(serial, number):
        return serial.count(b"init: ExitInfo { program: %d, reason: 2, code: 1 }" % number)

    def starts(serial, number):
        return serial.count(b"user start: program=%d\n" % number)

    with Machine(image, "hang") as machine:
        machine.wait(lambda s: starts(s, 4) == 1, 15)
        time.sleep(2)
        for number, limit in TURN_LIMITS.items():
            pauses = []
            for round in (1, 2, 3):
                started = time.monotonic()
                machine.vm.stdin.write(b"%d" % (4 + number))
                machine.vm.stdin.flush()
                machine.wait(lambda s: ends(s, number) == round, limit * 3 + 5, "no end")
                ended = time.monotonic()
                # A busy host makes it later, but nothing makes it earlier.
                assert ended - started >= limit * 0.9, f"{number} ended too soon"
                machine.wait(lambda s: starts(s, number) == round + 1, 10, "no restart")
                pauses.append(time.monotonic() - ended)
            assert pauses[2] > 0.3, f"no growing pause: {pauses}"
        serial = machine.serial()
        assert machine.idle() < IDLE_LIMIT
    # Nobody but the four was ended, not even those who called them.
    assert serial.count(b"ExitInfo") == 12, serial
    assert not guest_errors(machine.trace()), guest_errors(machine.trace())[:5]
    print("PASS crash-test image with trace: 12 loops ended and restarted, with growing pauses")


def check_hang_in_flight(image):
    """Data loops while the disk still owes it an answer, or is about to give one."""
    with tempfile.TemporaryDirectory(prefix="los") as scratch:
        scratch = Path(scratch)
        with Machine(image, "hang-in-flight", devices=fault_devices(scratch)) as machine:

            def send(data):
                start = len(machine.serial())
                machine.vm.stdin.write(data)
                machine.vm.stdin.flush()
                return start

            def works(serial, start):
                """Ended, started again, and the disk serves its next life."""
                new = serial[start:]
                at = new.find(b"user start: program=1\n")
                return (
                    b"init: ExitInfo { program: 1, reason: 2" in new[: max(at, 0)]
                    and [r[1] for r in reports(new[at:]) if r[0] == "disk"][-3:] == [""] * 3
                )

            machine.wait(lambda s: len(reports(s)) >= 10, 20)
            # The disk goes silent, so its request is under way until the kernel
            # gives up after 5 seconds. Only then does Data get to loop.
            start = send(b"B")
            asked = time.monotonic()
            time.sleep(0.5)
            send(b"5")
            time.sleep(0.5)
            send(b"r")
            machine.wait(lambda s: works(s, start), 40, "disk lost")
            took = time.monotonic() - asked
            assert took > 5 + TURN_LIMITS[1] * 0.9, f"only {took:.1f} s"
            # And at any moment of its steady work.
            start = send(b"5")
            machine.wait(lambda s: works(s, start), 40, "disk lost")
        assert not guest_errors(machine.trace()), guest_errors(machine.trace())[:5]
    print("PASS device-fault image: data loops with a disk request under way, disk usable")


REPORT = re.compile(
    r"(disk|screen) (?:Ok\(\(\)\)|Err\((\w+)\)) (true|false) took (\d+) late (\d+)"
)


def reports(serial):
    """(device, error or "", milliseconds it took, milliseconds late) each time."""
    found = REPORT.findall(serial.decode(errors="replace"))
    assert all(intact == "true" for _, _, intact, _, _ in found), "wrong disk data"
    return [(name, error, int(took), int(late)) for name, error, _, took, late in found]


def fault_devices(scratch):
    disk = scratch / "disk.img"
    disk.write_bytes(b"".join(bytes([n * 7 & 255]) * 512 for n in range(2048)))
    return [
        *("-drive", f"if=none,id=disk,format=raw,file={disk}"),
        *("-device", "virtio-blk-device,drive=disk,id=blk"),
        *("-device", "virtio-gpu-device,xres=480,yres=800"),
        *("-qmp", f"unix:{scratch}/qmp,server=on,wait=off"),
    ]


def check_faults(image):
    """Break one device at a time. The other one's owner shows whether the phone
    still runs, and must never be held up for long."""
    with tempfile.TemporaryDirectory(prefix="los") as scratch:
        scratch = Path(scratch)
        with Machine(image, "faults", devices=fault_devices(scratch)) as machine:

            def disturb(byte, device, enough, seconds, what):
                """Send a byte, then collect reports until `enough` of them.
                Return the device's own and the others' longest delay in ms."""
                start = len(machine.serial())
                machine.vm.stdin.write(byte)
                machine.vm.stdin.flush()

                def parts(serial):
                    all_of_them = reports(serial[start:])
                    mine = [r for r in all_of_them if r[0] == device]
                    return mine, [r for r in all_of_them if r[0] != device]

                machine.wait(lambda s: enough(*parts(s)), seconds, what)
                mine, others = parts(machine.serial())
                assert not any(error for _, error, _, _ in others), others
                return mine, max((took + late for _, _, took, late in others), default=0)

            def twice(what, attempt):
                # A stall caused by recovery comes every time, one caused by a
                # busy host does not. The kernel once waited a whole second.
                delay = min(attempt() for _ in range(2))
                assert delay < 500, f"{what} held up the rest for {delay} ms"
                return delay

            def recovered(mine, others):
                return (
                    any(error for _, error, _, _ in mine)
                    and [error for _, error, _, _ in mine[-3:]] == [""] * 3
                    and len(others) >= 10
                )

            def failed(mine, _):
                return any(error for _, error, _, _ in mine)

            def works(mine, _):
                return any(not error for _, error, _, _ in mine)

            def gone(mine, others):
                errors = [error for _, error, _, _ in mine]
                return "Unavailable" in errors and len(others) >= 10

            machine.wait(lambda s: len(reports(s)) >= 10, 20, "reports")
            control = Control(scratch / "qmp")
            for device, corrupt, silence in (
                ("screen", b"g", b"G"),
                ("disk", b"b", b"B"),
            ):

                def reset():
                    mine, delay = disturb(corrupt, device, recovered, 20, "reset")
                    errors = [error for _, error, _, _ in mine if error]
                    assert errors == ["Io"], mine
                    return delay

                def silent():
                    mine, delay = disturb(silence, device, failed, 30, "timeout")
                    error, took = next((e, t) for _, e, t, _ in mine if e)
                    assert error == "Io" and 4990 <= took < 7000, mine
                    _, after = disturb(b"r", device, works, 30, "end of silence")
                    return max(delay, after)

                delay = twice("a reset", reset)
                print(f"PASS {device}: comes back after a reset, others late {delay} ms")
                delay = twice("a timeout", silent)
                print(f"PASS {device}: gives up after 5 s, others late {delay} ms")
            control.send("screendump", filename=str(scratch / "screen.ppm"))
            check_picture(scratch / "screen.ppm", box=False)

            disturb(b"K", "disk", gone, 30, "end of the disk")
            start = len(machine.serial())
            machine.wait(
                lambda s: sum(r[0] == "screen" for r in reports(s[start:])) >= 20,
                20,
                "life without a disk",
            )
            print("PASS disk: given up when its interrupt never ends, the rest runs on")


def check_small_disk(image):
    """A disk the kernel cannot use must not be able to disturb it."""
    with tempfile.TemporaryDirectory(prefix="los") as scratch:
        scratch = Path(scratch)
        with Machine(image, "small-disk", devices=fault_devices(scratch)) as machine:
            machine.wait(lambda s: len(reports(s)) >= 10, 20, "reports")
            control = Control(scratch / "qmp")
            start = len(machine.serial())
            for size in (2 << 20, 3 << 20):
                control.send("block_resize", device="disk", size=size)
            machine.wait(
                lambda s: sum(r[0] == "screen" for r in reports(s[start:])) >= 20,
                20,
                "life after a resize",
            )
            found = reports(machine.serial())
            assert {e for name, e, _, _ in found if name == "disk"} == {"Unavailable"}
        print("PASS disk: an unusable one is refused and cannot interrupt")


def check_probe(feature, image, pattern):
    serial, trace, busy = run(image, feature, lambda s: s.count(b"\n") >= 2, 15)
    lines = serial.decode().splitlines()
    assert len(lines) == 2 and lines[0] + "\n" == GREETING.decode(), lines
    assert re.fullmatch(pattern, lines[1]), lines[1]
    # The kernel sleeps for good, also after a second fault while it stops.
    assert busy < IDLE_LIMIT, busy
    if feature == "probe-halt":
        assert trace.count("[Data Abort]") == 2, trace[-900:]
    print(f"PASS {feature}: {lines[1]}")


def main():
    image = build()
    check_normal(image)
    check_selftest(build("selftest", ["trace"]))
    check_devices(build("devices", ["trace"]))
    check_crash(build("crash"))
    # Not where the tester expects the image without trace.
    traced = ROOT / "programs/target/embedded/crash-trace-image"
    check_hang(build("crash", ["trace"], output=traced))
    check_hang_in_flight(build("faults", ["trace", "crash-test"]))
    check_faults(build("faults", ["trace"]))
    check_small_disk(build("faults", ["trace", "fault-small-disk"]))
    fault = r"Kernel fault: synchronous from EL1 esr={} elr=0x\w+ far=0x\w+"
    check_probe("probe-stack", build(features=["probe-stack"]), fault.format("0x960000\\w\\w"))
    check_probe("probe-text", build(features=["probe-text"]), fault.format("0x9600004f"))
    check_probe("probe-halt", build(features=["probe-halt"]), fault.format("0x960000\\w\\w"))
    return subprocess.call([sys.executable, ROOT / "e2e/run.py", "--image", image])


if __name__ == "__main__":
    raise SystemExit(main())
