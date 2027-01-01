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
7. The kernel also starts as an arm64 `Image`, at several addresses, with the
   Pixel 3a's memory layout, and refuses starts it cannot trust.

All of it runs on GICv2 and on GICv3, side by side, so two QEMUs at a time.
"""

import argparse
import json
import random
import re
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from build import beside, build, check_private  # noqa: E402
from device_tree import phone, text  # noqa: E402

# CPU seconds an idle guest may use in two. Measured at 0.00 to 0.01, even on a
# heavily loaded machine, in steps of 0.01.
IDLE_LIMIT = 0.05
GREETING = b"Hello, LittleOS kernel!\n"
RESULTS = ROOT / "target/kernel/qemu"
# Set by the command line.
GIC = 2


class Machine:
    """One QEMU process, killed on exit."""

    def __init__(
        self, image, name, memory=128, cpu="cortex-a57", devices=(), start="elf", options=""
    ):
        """`start` is "elf", "image" as QEMU starts Linux, or "none" if `devices`
        load everything themselves."""
        self.name = name
        self.logs = RESULTS / f"gicv{GIC}" / name
        self.logs.mkdir(parents=True, exist_ok=True)
        (self.logs / "exceptions.log").write_bytes(b"")
        command = (
            f"qemu-system-aarch64 -machine virt-11.1,gic-version={GIC}{options} -accel tcg -smp 1 -cpu {cpu} "
            f"-m {memory}M -nodefaults -display none -monitor none -serial stdio "
            "-nic none -no-reboot -global virtio-mmio.force-legacy=false "
            "-d int,guest_errors -D exceptions.log"
        ).split()
        escaped = str(image).replace(",", ",,")
        if start == "elf":
            command += ["-device", f"loader,file={escaped},cpu-num=0"]
        elif start == "image":
            command += ["-kernel", str(beside(image))]
        command += devices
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


def run(image, name, until, seconds, memory=128, cpu="cortex-a57", **more):
    """Boot until `until(serial)` holds. Return serial, the trace and CPU seconds."""
    with Machine(image, name, memory, cpu, **more) as machine:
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


def check_normal(image, start="elf"):
    for memory in (128, 256, 1024):
        serial, trace, busy = run(
            image, f"normal-{start}-{memory}", lambda s: s == GREETING, 15, memory, start=start
        )
        assert serial == GREETING, serial
        taken = set(re.findall(r"Taking exception \d+ \[([^\]]+)\]", trace))
        assert taken <= {"SVC", "IRQ"}, taken
        assert not guest_errors(trace), guest_errors(trace)[:5]
        # Every service is asleep, so the emulated CPU must be too.
        assert busy < IDLE_LIMIT, f"idle guest used {busy:.2f} s of CPU in 2 s"
        print(f"PASS normal image as {start}, {memory} MiB, idle CPU {busy / 2:.1%}")


def expected_tests():
    source = (ROOT / "programs/selftest/src/lib.rs").read_text()
    table = source[source.index("UI_CASES") : source.index("];")]
    names = re.findall(r'^\s*\("([a-z-]+)"', table, re.M)
    assert len(names) > 20
    return ["init-limits", *names, "churn", "runaway-preempted",
            "runaway-1-ended", "runaway-2-ended", "init-restarted"]  # fmt: skip


def check_selftest(image, start="elf"):
    for cpu in ("cortex-a53", "cortex-a57"):
        serial, trace, _ = run(
            image, f"selftest-{start}-{cpu}", lambda s: b"tests done" in s, 120, cpu=cpu, start=start
        )
        lines = serial.decode(errors="replace").splitlines()
        results = [line for line in lines if line.startswith("test ")]
        wanted = [f"test {name} ok" for name in expected_tests()]
        details = "\n".join(line for line in lines if not line.startswith("user"))
        assert results == wanted, details
        assert "no clock" not in serial.decode(), "virt has one"
        assert not guest_errors(trace), guest_errors(trace)[:5]
        print(f"PASS self-test image as {start}, {cpu}, {len(results)} tests")


# The Pixel 3a's memory: the holes both of its device trees agree on, see
# docs/architecture/pixel-kernel.md. The sizes of the banks are made up.
BANKS = [(0x80000000, 0x30000000), (0xB8000000, 0x8000000)]
HOLES = [
    (0x85700000, 0x600000),
    (0x85E00000, 0x100000),
    (0x85FC0000, 0x2F40000),
    (0x8B000000, 0x9800000),
    (0x9E400000, 0x1400000),
]
PICTURE = (0x9C000000, 0x2400000)
TREE_AT = 0x8A000000


def controller():
    if GIC == 2:
        return "arm,cortex-a15-gic", 0x8000000, 0x10000, 0x8010000, 0x10000
    return "arm,gic-v3", 0x8000000, 0x10000, 0x80A0000, 0xF60000


def place(scratch, name, contents, address, more=""):
    """Options that put these bytes into memory before the start."""
    path = scratch / name
    path.write_bytes(contents)
    escaped = str(path).replace(",", ",,")
    return ["-device", f"loader,file={escaped},addr={address:#x},force-raw=on{more}"]


# Starts the kernel at EL1 on a machine that starts at EL2. Kernels never do this.
# HCR_EL2: AArch64 below. The system registers of a GICv3 are given to EL1.
# Afterwards EL2 answers every call with -1.
FROM_LEVEL_2 = [
    0x58000240,  # ldr x0, tree
    0x58000261,  # ldr x1, address
    0x58000282,  # ldr x2, HCR
    0xD51C1102,  # msr HCR_EL2, x2
    0xD28078A2,  # mov x2, #0x3c5
    0xD51C4002,  # msr SPSR_EL2, x2
    0xD51C4021,  # msr ELR_EL2, x1
    0xD51CE07F,  # msr CNTVOFF_EL2, xzr
    0x10003F02,  # adr x2, vectors
    0xD51CC002,  # msr VBAR_EL2, x2
    0x580001C2,  # ldr x2, is it a GICv3
    0xB4000082,  # cbz x2, past the isb
    0xD28001E2,  # mov x2, #0xf
    0xD51CC9A2,  # msr ICC_SRE_EL2, x2
    0xD5033FDF,  # isb
    0xAA1F03E1,  # mov x1, xzr
    0xAA1F03E2,  # mov x2, xzr
    0xD69F03E0,  # eret
]
LEVEL_2_ANSWERS = [
    0x92800000,  # mov x0, #-0x1
    0xD69F03E0,  # eret
]


def lowered(tree_at, address):
    """That code, with its data after it and its vectors at 2 KiB."""
    code = struct.pack(f"<{len(FROM_LEVEL_2)}I", *FROM_LEVEL_2)
    code += struct.pack("<4Q", tree_at, address, 1 << 31, GIC == 3)
    # Synchronous, from EL1.
    return code.ljust(0xC00, b"\0") + struct.pack("<2I", *LEVEL_2_ANSWERS)


def mapped(tree_at, address, level):
    """Code that starts the kernel with the MMU on, at EL1 or EL2. Every address up to
    4 GiB is mapped to itself, so a kernel that did not look would run and write."""
    table = 0x7F001000
    # TCR: 39-bit addresses, 4 KiB pages, 36-bit physical. SCTLR: MMU and caches on.
    control = {1: 1 << 32 | 1 << 23 | 25, 2: 0x80810019}[level]
    data = (tree_at, address, table, control, 0xFF, 0x30C51835)
    words = 12
    # ldr x<n>, data[n]
    code = [0x58000000 | (words + n) << 5 | n for n in range(6)]
    code += [
        register | (0x40000 if level == 2 else 0)
        for register in (
            0xD5182002,  # msr TTBR0, x2
            0xD5182043,  # msr TCR, x3
            0xD518A204,  # msr MAIR, x4
        )
    ]
    code += [
        0xD5033FDF,  # isb
        0xD5181005 | (0x40000 if level == 2 else 0),  # msr SCTLR, x5
        0xD61F0020,  # br x1
    ]
    assert len(code) == words
    blocks = [n << 30 | (0x741 if level == 2 else 0x701) for n in range(4)]
    start = struct.pack(f"<{words}I6Q", *code, *data)
    return start.ljust(0x1000, b"\0") + struct.pack("<4Q", *blocks)


def loaded(scratch, image, address, tree, tree_at=TREE_AT, level_2=False, mmu_level=None):
    """Start the `Image` at this address as a bootloader does: `x0` points to the
    device tree and the other registers are zero."""
    # ldr x0, tree; ldr x1, entry; br x1; nop; tree: .quad; entry: .quad
    jump = struct.pack("<4I2Q", 0x58000080, 0x580000A1, 0xD61F0020, 0xD503201F, tree_at, address)
    if level_2:
        jump = lowered(tree_at, address)
    if mmu_level:
        jump = mapped(tree_at, address, mmu_level)
    return [
        *place(scratch, "kernel", beside(image).read_bytes(), address),
        *place(scratch, "tree", tree, tree_at),
        *place(scratch, "jump", jump, 0x7F000000, ",cpu-num=0"),
    ]


def check_layout(image, name="layout", clock=True):
    """The self-tests with the Pixel's memory layout at its real addresses. The
    edges of the holes must stay as they were. That no page of a hole is ever
    allocated or mapped is shown by the host tests."""
    pattern = random.Random(3).randbytes(4096)
    # With text on it the picture does not stay as it was.
    holes = HOLES if name == "pixel-like" else [*HOLES, PICTURE]
    # The tree itself is on both lists, as a bootloader may do.
    tree = phone(controller(), BANKS, [*holes, (TREE_AT, 0x1000)], reserve=[(TREE_AT, 0x1000)])
    with tempfile.TemporaryDirectory(prefix="los") as scratch:
        scratch = Path(scratch)
        devices = loaded(scratch, image, 0x80080000, tree)
        # Between the banks is a hole that only the banks tell of.
        edges = [at for base, size in holes for at in (base, base + size - 4096)]
        edges += [0xB0000000, 0xB7FFF000, 0x7FFFF000]
        for index, at in enumerate(edges):
            devices += place(scratch, f"hole{index}", pattern, at)
        devices += ["-qmp", f"unix:{scratch}/qmp,server=on,wait=off"]
        with Machine(image, name, 3072, devices=devices, start="none") as machine:
            machine.wait(lambda s: b"tests done" in s, 180)
            control = Control(scratch / "qmp")
            for at in edges:
                kept = scratch / "kept"
                control.send("pmemsave", val=at, size=4096, filename=str(kept))
                assert kept.read_bytes() == pattern, f"changed at {at:#x}"
        lines = machine.serial().decode(errors="replace").splitlines()
        results = [line for line in lines if line.startswith("test ")]
        assert results == [f"test {name} ok" for name in expected_tests()], lines
        assert ("no clock" in " ".join(lines)) != clock
        assert not guest_errors(machine.trace()), guest_errors(machine.trace())[:5]
    print(f"PASS the Pixel's memory layout, {name}: {len(results)} tests, {len(edges)} edges untouched")


def letters():
    """The kernel's font, as the pixels of one cell without colour."""
    source = (ROOT / "kernel/src/screen/font.rs").read_text()
    rows = re.findall(r"^    \[((?:0x\w\w, ){6}0x\w\w)\], //", source, re.M)
    assert len(rows) == 95
    found = {}
    for index, text in enumerate(rows):
        dots = [0, *(int(row, 16) for row in text.split(", ")), 0]
        lines = []
        for row in dots:
            line = b"\0" * 2 + b"".join(bytes([row >> bit & 1]) * 4 for bit in (4, 3, 2, 1, 0))
            lines += [line + b"\0" * 2] * 4
        found[b"".join(lines)] = chr(0x20 + index)
    return found


def read_screen(picture):
    """The text on the picture, by comparing every pixel with the font."""
    known, stride, lines = letters(), 1080 * 4, []
    assert set(picture[3::4]) == {0xFF}, "the unused byte of every pixel"
    assert picture[0::4] == picture[1::4] == picture[2::4] and set(picture[0::4]) <= {0, 0xFF}
    ink = picture[0::4].replace(b"\xff", b"\1")
    for top in range(0, 61 * 36, 36):
        rows = [ink[(top + y) * stride // 4 :][:1080] for y in range(36)]
        cells = (b"".join(row[x : x + 24] for row in rows) for x in range(0, 45 * 24, 24))
        lines.append("".join(known[cell] for cell in cells).rstrip())
    assert not any(ink[61 * 36 * 1080 :]), "below the last line"
    return lines


def check_silent_starts(image):
    """Starts that end before Rust runs. All the kernel can show is a white band,
    and not even that if the MMU is on. The rest stays as the bootloader left it."""
    base, size = PICTURE
    noise = random.Random(4).randbytes(size)
    tree = phone(controller(), BANKS, HOLES)

    def boot(name, address, band, mmu_level=None):
        options = ",virtualization=on" if mmu_level == 2 else ""
        with tempfile.TemporaryDirectory(prefix="los") as scratch:
            scratch = Path(scratch)
            devices = loaded(scratch, image, address, tree, mmu_level=mmu_level)
            devices += place(scratch, "noise", noise, base)
            devices += ["-qmp", f"unix:{scratch}/qmp,server=on,wait=off"]
            with Machine(
                image, name, 3072, devices=devices, start="none", options=options
            ) as machine:
                assert machine.idle() < IDLE_LIMIT
                control = Control(scratch / "qmp")
                # It sleeps in the kernel's own code, with the MMU as it was.
                registers = control.send("human-monitor-command", **{"command-line": "info registers"})
                at = int(re.search(r"PC=(\w+)", registers)[1], 16)
                assert address <= at < address + 0x10000, registers
                level = mmu_level or 1
                assert f"EL{level}h" in registers, registers
                kept = scratch / "kept"
                control.send("pmemsave", val=base, size=size, filename=str(kept))
                picture = kept.read_bytes()
        assert not machine.serial() and "Taking exception" not in machine.trace(), name
        assert not guest_errors(machine.trace()), guest_errors(machine.trace())[:5]
        assert picture == b"\xff" * band + noise[band:], name

    boot("screen-odd-start", 0x80080800, 4320 * 64)
    for level in (1, 2):
        boot(f"screen-mmu-level-{level}", 0x80080000, 0, mmu_level=level)
    print("PASS a white band if it is too early for text, nothing if the MMU is on at EL1 or EL2")


def check_screen(image):
    """What the kernel writes on a bootloader's picture, on the Pixel's memory."""
    described = {
        "compatible": text("simple-framebuffer"),
        "width": struct.pack(">I", 1080),
        "height": struct.pack(">I", 2220),
        "stride": struct.pack(">I", 4320),
        "format": text("a8r8g8b8"),
    }
    base, size = PICTURE
    visible = 4320 * 2220
    noise = random.Random(4).randbytes(size)

    def boot(name, chosen, until, tree=None):
        # Nothing but the kernel itself says that the picture is not free RAM.
        tree = tree or phone(controller(), BANKS, HOLES, {"framebuffer@9c000000": (chosen, {})})
        with tempfile.TemporaryDirectory(prefix="los") as scratch:
            scratch = Path(scratch)
            devices = loaded(scratch, image, 0x80080000, tree)
            devices += place(scratch, "noise", noise, base)
            devices += ["-qmp", f"unix:{scratch}/qmp,server=on,wait=off"]
            with Machine(image, name, 3072, devices=devices, start="none") as machine:
                machine.wait(until, 20)
                assert machine.idle() < IDLE_LIMIT
                kept = scratch / "kept"
                Control(scratch / "qmp").send("pmemsave", val=base, size=size, filename=str(kept))
                picture = kept.read_bytes()
            (machine.logs / "picture.raw").write_bytes(picture[:visible])
        assert not guest_errors(machine.trace()), guest_errors(machine.trace())[:5]
        assert picture[visible:] == noise[visible:], "drawn below the picture"
        shown = read_screen(picture[:visible])
        serial = machine.serial().decode().splitlines()
        # Long lines go on in the next one.
        wrapped = [line[at : at + 45] for line in serial for at in range(0, len(line) or 1, 45)]
        return shown, wrapped + [""] * (61 - len(wrapped)), serial

    timer = b"timer interrupt 27 came\n"
    shown, wanted, serial = boot("screen", described, lambda s: timer in s)
    assert shown == wanted, shown
    for line in [
        "EL1, kernel at 0x80080000",
        "no watchdog runs",
        "RAM 0x80000000 to 0xb0000000",
        "RAM 0xb8000000 to 0xc0000000",
        "Hello, LittleOS kernel!",
    ]:
        assert line in serial, serial

    shown, wanted, _ = boot("screen-refused", described, lambda s: s.endswith(b"\n") and b"panic" in s,
                            tree=b"\0" * 64)  # fmt: skip
    assert shown == wanted and "no device tree" in " ".join(shown), shown

    other = {**described, "width": struct.pack(">I", 720)}
    shown, _, serial = boot("screen-other", other, lambda s: timer in s)
    # It says so there, and draws nothing more. The rest runs on.
    assert [line for line in shown if line][-1] == "the device tree describes another picture", shown
    assert "Hello, LittleOS kernel!" in serial and "Hello, LittleOS kernel!" not in shown
    print("PASS text on the picture, pixel by pixel, also before a stop")


def check_light(images):
    """The builds that restart the machine 20 s and 40 s after the greeting."""

    def boot(name, firmware, level_2, image=images / "light"):
        """Until QEMU ends by itself, which a restart does here, or the kernel
        says that there is none."""
        tree = phone(controller(), BANKS, HOLES, firmware=firmware)
        options = ",virtualization=on" if level_2 else ""
        with tempfile.TemporaryDirectory(prefix="los") as scratch:
            devices = loaded(Path(scratch), image, 0x80080000, tree, level_2=level_2)
            with Machine(image, name, 3072, devices=devices, start="none", options=options) as machine:
                machine.wait(lambda s: GREETING in s, 20)
                start, limit = time.monotonic(), 50
                while machine.vm.poll() is None and b"no restart" not in machine.serial():
                    assert time.monotonic() - start < limit, machine.serial()
                    if b"failed" in machine.serial():
                        break
                    time.sleep(0.02)
                took, ended = time.monotonic() - start, machine.vm.poll()
                if ended is None:
                    assert machine.idle() < IDLE_LIMIT, "it must run on"
        assert not guest_errors(machine.trace()), guest_errors(machine.trace())[:5]
        return machine.serial().decode().removeprefix(GREETING.decode()), took, ended

    for name, firmware, level_2 in (("hvc", "hvc", False), ("smc", "smc", True)):
        times = []
        for delay, image in ((20, "light"), (40, "light-40")):
            said, took, ended = boot(f"{image}-{name}", firmware, level_2, images / image)
            assert (said, ended) == (f"restart in {delay} s\nrestarting\n", 0), (name, said, ended)
            assert delay - 0.2 < took < delay + 2, (name, delay, took)
            times.append(took)
        # What tells our restart from one that something else makes.
        assert 19 < times[1] - times[0] < 21, (name, times)
        print(f"PASS restart by {name.upper()} {times[0]:.1f} s and {times[1]:.1f} s after the greeting")
    waits = "restart in 20 s\nrestarting\n"
    # Called with the other instruction, our own EL2 answers.
    said, took, ended = boot("light-returns", "hvc", True)
    assert (said, ended) == (waits + "the restart failed: -1\n", None) and took > 19.8, said
    said, _, ended = boot("light-none", None, False)
    assert (said, ended) == ("no restart: no PSCI in the device tree\n", None), said
    print("PASS what is said when the restart fails, or there is none")


def check_package():
    """The files for a Pixel 3a, taken apart as its bootloader would. No phone and
    no QEMU: only that they are what they should be."""
    trees = [phone(("arm,gic-v3", 0x17A00000, 0x10000, 0x17A60000, 0x100000), BANKS, HOLES)] * 2
    with tempfile.TemporaryDirectory(prefix="los") as scratch:
        tree = Path(scratch) / "trees"
        tree.write_bytes(b"".join(trees))
        command = [sys.executable, ROOT / "tools/build.py", "--board", "pixel3a"]
        output = ["--output", str(Path(scratch) / "kernel"), "--device-tree"]
        made = subprocess.check_output([*command, *output, tree], text=True)
        packed = Path(made.splitlines()[-1]).read_bytes()
        raw = (Path(scratch) / "kernel.Image").read_bytes()
        for light in ("first-light", "first-light-40"):
            subprocess.check_output([*command, "--features", light, *output, tree])
        for bad in (b"", b"text", trees[0][:-1], trees[0] + b"more"):
            tree.write_bytes(bad)
            result = subprocess.run([*command, *output, tree], capture_output=True, text=True)
            assert result.returncode and "device tree" in result.stderr, result
    fields = struct.unpack_from("<8s10I", packed)
    magic, kernel, _, ramdisk, _, second, _, _, page, version, _ = fields
    assert (magic, second, page, version) == (b"ANDROID!", 0, 4096, 0), fields
    assert not any(packed[64 : 64 + 512]), "command line"
    inflate = zlib.decompressobj(wbits=31)
    assert inflate.decompress(packed[page : page + kernel]) == raw
    # What follows the compressed kernel is where the device trees are looked for.
    assert inflate.unused_data == b"".join(trees)
    start = page + -(-kernel // page) * page
    assert packed[start : start + 6] == b"070701" and ramdisk
    assert len(packed) == start + page
    check_private("the boot image", packed)
    check_private("the Pixel 3a's Image", raw)
    offset, size, flags = struct.unpack_from("<QQQ", raw, 8)
    assert (offset, flags, raw[56:60]) == (0x80000, 0xA, b"ARMd") and size > len(raw)
    print("PASS files for a Pixel 3a, which have never run on one")


def check_starts(image):
    """Starts that are unusual, and starts that must be refused with one line."""

    def boot(name, tree, wanted, address=0x80080000, tree_at=TREE_AT, options="", start="none"):
        with tempfile.TemporaryDirectory(prefix="los") as scratch:
            devices = [] if start != "none" else loaded(Path(scratch), image, address, tree, tree_at)
            serial, trace, busy = run(
                image, name, lambda s: s.endswith(b"\n"), 15, 3072,
                devices=devices, start=start, options=options,
            )  # fmt: skip
        assert re.fullmatch(wanted, serial.decode()), (name, serial)
        assert busy < IDLE_LIMIT and not guest_errors(trace), (name, busy, guest_errors(trace)[:5])

    def tree(banks=BANKS, holes=HOLES, **more):
        return phone(controller(), banks, holes, **more)

    healthy = GREETING.decode()
    boot("start-odd-address", tree(), healthy, address=0xA0123000)
    boot("start-second-bank", tree(), healthy, address=0xB8000000)
    # Reached only through its tables: far more holes than blocks to go round.
    many = [(0x8C000000 + 0x301000 * n, 0x1000) for n in range(58)]
    boot("start-many-holes", tree(holes=many), healthy)
    print("PASS starts at 3 addresses, with 58 holes")

    good = tree()
    refused = {
        "no-tree": (b"\0" * 64, "no device tree"),
        "cut-tree": (good[:4] + struct.pack(">I", len(good) // 2) + good[8:], "damaged device tree"),
        "too-many-holes": (
            tree(holes=[(0x8C000000 + 0x2000 * n, 0x1000) for n in range(70)]),
            "too many reserved regions",
        ),
        "too-many-banks": (tree([(0x80000000 + n * 0x2000000, 0x1000000) for n in range(17)]),
                           "too many RAM banks"),
        "endless-hole": (tree(holes=[(0x90000000, 2**64 - 1)]), "region at 0x90000000 is too large"),
        "endless-bank": (tree([(0x80000000, 2**64 - 1)]), "region at 0x80000000 is too large"),
        "high-bank": (tree([(0x80000000, 1 << 39)]), "RAM bank at 0x80000000 ends too high"),
        "kernel-in-hole": (tree(holes=[(0x80100000, 0x1000)]), "the kernel is not in free RAM"),
        "kernel-outside": (tree([(0xA0000000, 0x10000000)]), "the kernel is not in free RAM"),
        "other-controller": (phone((controller()[0], 0x17A00000, 0x10000, 0x17A60000, 0x100000),
                                   BANKS, HOLES), "unknown interrupt controller"),
        "little-memory": (tree([(0x80000000, 0x700000)]), "not enough memory"),
    }  # fmt: skip
    for name, (blob, reason) in refused.items():
        boot(name, blob, rf"Kernel panic: cannot start: {re.escape(reason)} at src/main\.rs:\d+\n")
    boot("odd-tree", good, r"Kernel panic: cannot start: no device tree at .*\n", tree_at=TREE_AT + 4)
    boot("level-2", good, r"Kernel panic: started at EL2, not EL1 at .*\n", options=",virtualization=on")
    boot("elf-level-2", good, r"Kernel panic: started at EL2, not EL1 at .*\n",
         options=",virtualization=on", start="elf")  # fmt: skip
    print(f"PASS {len(refused) + 3} starts refused, each with one line")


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
        return self.finish()

    def write(self, command, **arguments):
        """Queue a command. Each needs one `finish` later."""
        self.stream.write(json.dumps({"execute": command, "arguments": arguments}))

    def finish(self):
        while True:
            answer = json.loads(self.stream.readline())
            if "error" in answer:
                raise AssertionError(answer)
            if "return" in answer:
                return answer["return"]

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


IMAGES = {
    "phone": ("phone", []),
    "selftest": ("selftest", ["trace"]),
    "screen": ("phone", ["screen"]),
    "pixel-like": ("selftest", ["screen", "trace"]),
    "light": ("phone", ["first-light"]),
    "light-40": ("phone", ["first-light-40"]),
    "devices": ("devices", ["trace"]),
    "crash": ("crash", []),
    "hang": ("crash", ["trace"]),
    "hang-in-flight": ("faults", ["trace", "crash-test"]),
    "faults": ("faults", ["trace"]),
    "small-disk": ("faults", ["trace", "fault-small-disk"]),
    "probe-stack": ("phone", ["probe-stack"]),
    "probe-text": ("phone", ["probe-text"]),
    "probe-halt": ("phone", ["probe-halt"]),
}
FAULT = r"Kernel fault: synchronous from EL1 esr={} elr=0x\w+ far=0x\w+"


def check_all(images):
    """Everything here, on one version of the interrupt controller."""
    check_normal(images / "phone")
    check_normal(images / "phone", "image")
    check_starts(images / "phone")
    check_selftest(images / "selftest")
    check_selftest(images / "selftest", "image")
    check_layout(images / "selftest")
    # Text on the picture and no clock, as on the Pixel.
    check_layout(images / "pixel-like", "pixel-like", clock=False)
    check_screen(images / "screen")
    check_silent_starts(images / "screen")
    check_light(images)
    check_devices(images / "devices")
    check_crash(images / "crash")
    check_hang(images / "hang")
    check_hang_in_flight(images / "hang-in-flight")
    check_faults(images / "faults")
    check_small_disk(images / "small-disk")
    check_probe("probe-stack", images / "probe-stack", FAULT.format("0x960000\\w\\w"))
    check_probe("probe-text", images / "probe-text", FAULT.format("0x9600004f"))
    check_probe("probe-halt", images / "probe-halt", FAULT.format("0x960000\\w\\w"))


def main():
    global GIC
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--gic", type=int, choices=(2, 3), help="only this version, no black-box test")
    parser.add_argument("--images", type=Path, help="use the images built here by an earlier run")
    options = parser.parse_args()
    images = options.images or RESULTS / "images"
    if not options.images:
        for name, (variant, features) in IMAGES.items():
            build(variant, features, output=images / name)
        # Also where the tester looks for them.
        shipped = build()
        crash = build("crash")
        check_package()
        made = [*(images / name for name in IMAGES), shipped, crash]
        for image in (file for elf in made for file in (elf, beside(elf))):
            check_private(image, image.read_bytes())
        print(f"PASS no path of this computer in {len(made)} images, each as ELF and Image")
    if options.gic:
        GIC = options.gic
        check_all(images)
        return 0
    # Each run is one QEMU at a time.
    command = [sys.executable, "-u", __file__, "--images", str(images), "--gic"]
    logs = {version: RESULTS / f"gicv{version}.log" for version in (2, 3)}
    runs = {}
    for version, log in logs.items():
        with log.open("wb") as out:
            runs[version] = subprocess.Popen(
                [*command, str(version)], stdout=out, stderr=subprocess.STDOUT
            )
    failed = [version for version, child in runs.items() if child.wait()]
    for version, log in logs.items():
        print(f"GICv{version}:\n{log.read_text(errors='replace')}", flush=True)
    if failed:
        raise SystemExit(f"FAILED with GIC version {failed}")
    if options.images:
        return 0
    return subprocess.call([sys.executable, ROOT / "e2e/run.py", "--image", shipped])


if __name__ == "__main__":
    raise SystemExit(main())
