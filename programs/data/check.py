"""Check the shipped data service on QEMU with a real disk image.

Usage: python3 programs/data/check.py [--target-dir DIR] [--rounds N] [--full]

Two clients stand in for Phone and Ui. QEMU is killed at random moments while
they write, then booted again on the same image, where everything acknowledged
has to be there. Then one bit of that image is flipped and it is booted again.
Killing QEMU loses guest memory but not writes the host already
has, so this does not test flushing: crates/store/tests/durability.rs does.
--full also fills a 16 MiB disk to its limit and times it.
--large instead starts on large and slow disks and prints the service's longest
turn, which the kernel limits. The disks are sparse files in $TMPDIR. For a slow
host, build first and then run it under `taskpolicy -b`.
"""

import argparse
import random
import re
import sys
import tempfile
import time
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tools"), str(ROOT / "tests")]
import build  # noqa: E402
from kernel_boot import Machine  # noqa: E402

build.VARIANTS["data"] = {
    "init": "init",
    "data": "data",
    "phone": "data-check-phone",
    "location": "selftest-location",
    "ui": "data-check-ui",
}


def boot(image, name, disk=None):
    devices = []
    if disk:
        devices = [
            *("-drive", f"if=none,id=disk,format=raw,file={disk}"),
            *("-device", "virtio-blk-device,drive=disk"),
        ]
    return Machine(image, name, devices=devices)


def wait(machine, pattern, seconds):
    def seen(serial):
        for bad in (b"FAILED", b"user stuck"):
            assert bad not in serial, serial[-900:]
        return re.search(pattern, serial)

    machine.wait(seen, seconds, pattern)
    return [int(n) for n in re.findall(rb"\d+", seen(machine.serial())[0])]


def saved(machine):
    counts = re.findall(rb"saved (\d+) slowest", machine.serial())
    return int(counts[-1]) if counts else 0


def check_kills(image, disk, rounds):
    """1 MiB, so that the journal compacts every few hundred messages."""
    disk.write_bytes(bytes(1 << 20))
    rng = random.Random(1)
    acknowledged = 0
    generations = set()
    for start in range(rounds):
        with boot(image, "data-kill", disk) as machine:
            read, starts, took = wait(machine, rb"check read \d+ starts \d+ in \d+ us", 120)
            assert starts == start
            # One more may have been saved but not reported.
            assert acknowledged <= read <= acknowledged + 1, (acknowledged, read)
            if start == rounds - 1:
                break
            # By progress, not time, so that a slow host tests as much. The disk
            # holds about 1400 messages, and a full one would test nothing more.
            target = read + rng.randrange(20, 100)
            machine.wait(lambda _: saved(machine) >= target, 300, "progress")
            time.sleep(rng.uniform(0, 0.02))
        serial = machine.serial()
        assert b"FAILED" not in serial and b"refused" not in serial, serial[-900:]
        acknowledged = max(read, saved(machine))
        image_bytes = disk.read_bytes()
        region = int.from_bytes(image_bytes[12:16], "little")
        for sector in (1, 1 + region):
            header = image_bytes[sector * 512 :][:16]
            generations.add(int.from_bytes(header[8:], "little"))
        print(f"  start {start}: read {read} in {took} us, then saved {acknowledged}")
    assert acknowledged > 100
    assert max(generations) >= 3, f"too few compactions: {generations}"
    print(f"PASS {rounds} starts, {read} messages, generation {max(generations)}")


def check_unusable(image, disk):
    foreign = b"\x7fELF" + bytes(random.Random(2).randbytes((1 << 20) - 4))
    newer = b"LittleOS" + (2).to_bytes(4, "little") + bytes((1 << 20) - 12)
    for name, content, fault in [
        ("no disk", None, b"Unavailable"),
        ("foreign disk", foreign, b"Storage"),
        ("newer version", newer, b"Storage"),
        ("tiny disk", bytes(65536), b"Storage"),
    ]:
        if content:
            disk.write_bytes(content)
        with boot(image, "data-unusable", content and disk) as machine:
            wait(machine, b"check fault " + fault, 60)
            time.sleep(1)
        assert b"init:" not in machine.serial(), machine.serial()
        assert not content or disk.read_bytes() == content, f"{name} was written"
        print(f"PASS {name}: answers {fault.decode()}, left untouched")


def check_damage(image, disk):
    """Uses the disk that check_kills leaves. One bit of a change that a later one
    replaced is flipped, so nothing the clients check may be missing."""
    content = bytearray(disk.read_bytes())
    region = int.from_bytes(content[12:16], "little")

    def generation(start):
        header = content[start * 512 :][:16]
        return int.from_bytes(header[8:], "little") if header[0] == 0xFF else 0

    start = max((1, 1 + region), key=generation)
    changes = []
    for sector in range(start + 1, start + region):
        frame = content[sector * 512 :][:512]
        if frame[:5] == b"\xffLJ1\x02" and frame[8:16] == content[start * 512 + 8 :][:8]:
            size = int.from_bytes(frame[20:24], "little")
            changes.append((sector, bytes(frame[28 : 28 + size])))
    replaced = [s for s, body in changes[:-4] if body[0] == 3 and body.endswith(b"!")]
    content[replaced[len(replaced) // 2] * 512 + 30] ^= 1
    disk.write_bytes(content)
    for boots in range(2):
        with boot(image, "data-damage", disk) as machine:
            wait(machine, rb"check recovered", 120)
            read, _, _ = wait(machine, rb"check read \d+ starts \d+ in \d+ us", 120)
            if boots == 0:
                expected = read
        assert b"FAILED" not in machine.serial(), machine.serial()[-900:]
        # The clients save more after each start.
        assert read >= expected > 100
        if boots == 0:
            after = disk.read_bytes()
            other = 1 + region if start == 1 else 1
            assert after[other * 512 :][:8] == b"\xffREGION1", "no recovered copy"
    print(f"PASS damaged change: recovered, all {expected} messages kept")


def check_last(image, disk):
    """The newest change of all, on a disk that filled up and fell quiet."""
    disk.write_bytes(bytes(513 * 512))
    with boot(image, "data-last", disk) as machine:
        wait(machine, rb"full \d+ slowest \d+ us", 300)
        # Not a limit for the service, which needs no more than a write.
        time.sleep(1)
    content = disk.read_bytes()
    regions = {1: 0, 257: 0}
    frames = []
    for sector in range(1, 513):
        frame = content[sector * 512 :][:512]
        if frame[:8] == b"\xffREGION1":
            regions[sector] = int.from_bytes(frame[8:16], "little")
        elif frame[:5] == b"\xffLJ1\x02":
            size = int.from_bytes(frame[20:24], "little")
            order = [int.from_bytes(frame[a:b], "little") for a, b in ((8, 16), (16, 20))]
            frames.append((*order, size, sector))
    frames.sort()
    (*last, size, sector), (*end, nothing, _) = frames[-2:]
    assert last[0] == end[0] == max(regions.values()) and last[1] + 1 == end[1], frames[-3:]
    assert size > 0 and nothing == 0, "the end is not marked"
    bad = bytearray(content)
    bad[sector * 512 + 30] ^= 1
    for name, start, noticed in [("sound", content, False), ("damaged", bad, True)]:
        disk.write_bytes(start)
        with boot(image, "data-last", disk) as machine:
            wait(machine, rb"check recovered" if noticed else rb"check read \d+", 60)
        assert noticed == (b"check recovered" in machine.serial()), name
    print("PASS newest change: marked, and damage to it is noticed")


def check_full(image, disk):
    disk.write_bytes(bytes(16 << 20))
    with boot(image, "data-full", disk) as machine:
        full, slowest = wait(machine, rb"full \d+ slowest \d+ us", 1800)
        turn, hold = longest(machine)
    print(f"  full at {full} messages, slowest save {slowest / 1000} ms")
    print(f"  longest turn {turn} ms, hold {hold} ms")
    with boot(image, "data-full", disk) as machine:
        read, _, took = wait(machine, rb"check read \d+ starts \d+ in \d+ us", 1800)
    assert read == full
    print(f"PASS full disk: read {read} messages back in {took / 1e6} s")


def longest(machine):
    """The service's longest turn and hold so far, in milliseconds."""

    def most(kind):
        found = re.findall(kind + rb": program=1 us=(\d+)", machine.serial())
        return max(map(int, found), default=0) / 1000

    return most(b"turn"), most(b"hold")


def start_large(image, disk, name, pattern, wait_for=600):
    with boot(image, "data-large", disk) as machine:
        wait(machine, pattern, wait_for)
        # What it does once nobody waits counts as well.
        time.sleep(1)
        serial = machine.serial()
        assert b"init:" not in serial, serial[-900:]
        turn, hold = longest(machine)
    opened = re.search(rb"check opened in (\d+)", serial)
    took = f"ready in {int(opened[1]) / 1e6:.2f} s, " if opened else ""
    away = "clients turned away first, " if b"fault Unavailable" in serial else ""
    print(f"  {name}: {took}{away}longest turn {turn} ms, hold {hold} ms")
    assert turn < 500 and hold < 2000, name
    # Those who were turned away hear about it.
    assert not (opened and away) or b"check told" in serial, serial[-900:]
    return serial


def create(disk, size):
    disk.unlink(missing_ok=True)
    with disk.open("wb") as file:
        file.truncate(size)


READY = rb"check read \d+ starts \d+ in \d+ us"


def check_large(image, disk):
    for size in (64 << 20, 1 << 30, 4 << 30):
        create(disk, size)
        start_large(image, disk, f"blank, {size >> 20} MiB", READY)
        start_large(image, disk, f"formatted, {size >> 20} MiB", READY)
        assert disk.stat().st_size == size
    for at in (3 << 30, (4 << 30) - 1):
        create(disk, 4 << 30)
        with disk.open("r+b") as file:
            file.seek(at)
            file.write(b"x")
        before = disk.stat()
        name = f"4096 MiB with one byte at {at / (1 << 30):.2f} GiB"
        serial = start_large(image, disk, name, rb"check fault Storage")
        assert b"check opened" not in serial
        after = disk.stat()
        assert (after.st_mtime_ns, after.st_blocks) == (before.st_mtime_ns, before.st_blocks)
        with disk.open("rb") as file:
            assert not any(file.read(1 << 20)), "written"
    full, broken = full_disk()
    for name, content in [
        ("full journal, then compaction", full),
        ("full journal, recovery", broken),
        ("journal of deletions", deletions()),
        ("false frame headers", false_headers()),
    ]:
        create(disk, 64 << 20)
        with disk.open("r+b") as file:
            file.write(content)
        serial = start_large(image, disk, name, READY)
        assert (b"check recovered" in serial) == (content is broken), name
    print("PASS large disks: every turn and wait is short, only blank ones formatted")


REGION = 16384


def sealed(head, body=b""):
    return head + zlib.crc32(head + body).to_bytes(4, "little") + body


class Region:
    """Writes region 0 as docs/architecture/storage-format.md has it."""

    def __init__(self, snapshot=()):
        self.data = bytearray()
        self.count = 0
        for body in snapshot:
            self.frame(1, body)
        header = b"\xffREGION1" + (1).to_bytes(8, "little")
        self.header = sealed(header + self.count.to_bytes(4, "little"))

    def frame(self, kind, body, claimed=None):
        size = len(body) if claimed is None else claimed
        head = b"\xffLJ1" + bytes([kind, 0, 0, 0]) + (1).to_bytes(8, "little")
        head += self.count.to_bytes(4, "little") + size.to_bytes(4, "little")
        frame = sealed(head, body)
        self.data += frame + bytes(-len(frame) % 512)
        self.count += 1

    def room(self):
        return REGION - 1 - len(self.data) // 512

    def disk(self):
        first = b"LittleOS" + (1).to_bytes(4, "little") + REGION.to_bytes(4, "little")
        return b"".join([sealed(first).ljust(512, b"\0"), self.header.ljust(512, b"\0"), self.data])


def message(ident, conversation, size):
    # Numbers from the ranges reserved for fiction.
    number = f"+1{200 + conversation // 100}55501{conversation % 100:02}".encode()
    head = b"\3" + ident.to_bytes(4, "little") + bytes([len(number)]) + number
    return head + bytes(8) + b"\1" + size.to_bytes(2, "little") + b"x" * size


def full_disk():
    """Every limit reached and no room for a change. Also with one change damaged."""
    settings = b"\x09\0\1\2\1" + (600).to_bytes(2, "little")
    records = [settings]
    for n in range(99):
        name, number = f"Start {n:02}".encode(), b"0491570110"
        lengths = bytes([len(name)]), bytes([len(number)])
        records.append(b"\1" + (n + 1).to_bytes(4, "little") + lengths[0] + name + lengths[1] + number)
    records += [message(1000 + n, n % 5001, 380) for n in range(10_000)]
    for n in range(500):
        number = b"\x0a0491570006"
        records.append(b"\6" + (20_000 + n).to_bytes(4, "little") + number + b"\2" + bytes(12) + b"\1")
    bodies = [b""]
    for record in records:
        if len(bodies[-1]) + len(record) > 32_000:
            bodies.append(b"")
        bodies[-1] += record
    region = Region(bodies)
    while region.room():
        region.frame(2, b"\x08")
    full = region.disk()
    broken = bytearray(full)
    # In the middle of the changes, and the settings are kept.
    broken[(2 + REGION - 1000) * 512 + 28] ^= 1
    return full, broken


def deletions():
    """The oldest message goes and a new one comes, over and over."""
    region = Region()
    ident = 1
    for _ in range(100):
        region.frame(2, b"".join(message(ident + n, n, 20) for n in range(100)))
        ident += 100
    while region.room() > 2:
        gone = b"\5\1\0" + (ident - 10_000).to_bytes(4, "little")
        region.frame(2, gone + message(ident, ident % 5001, 20))
        ident += 1
    return region.disk()


def false_headers():
    """Each sector seems to start a later frame of the largest size."""
    region = Region()
    region.count = 1
    while region.room():
        region.frame(2, b"", 65_508)
    return region.disk()


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--target-dir")
    parser.add_argument("--rounds", type=int, default=12)
    parser.add_argument("--full", action="store_true")
    parser.add_argument("--large", action="store_true")
    parser.add_argument("--image", type=Path, help="use this one instead of building")
    options = parser.parse_args()
    image = options.image or build.build("data", ["trace"], options.target_dir)
    sys.stdout.reconfigure(line_buffering=True)
    print(f"image {image}")
    with tempfile.TemporaryDirectory(prefix="los") as scratch:
        disk = Path(scratch) / "disk.img"
        if options.large:
            return check_large(image, disk)
        check_unusable(image, disk)
        check_kills(image, disk, options.rounds)
        check_damage(image, disk)
        check_last(image, disk)
        if options.full:
            check_full(image, disk)


if __name__ == "__main__":
    main()
