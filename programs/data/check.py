"""Check the shipped data service on QEMU with a real disk image.

Usage: python3 programs/data/check.py [--target-dir DIR] [--rounds N] [--full]

Two clients stand in for Phone and Ui. QEMU is killed at random moments while
they write, then booted again on the same image, where everything acknowledged
has to be there. Then one bit of that image is flipped and it is booted again.
Killing QEMU loses guest memory but not writes the host already
has, so this does not test flushing: crates/store/tests/durability.rs does.
--full also fills a 16 MiB disk to its limit and times it.
"""

import argparse
import random
import re
import sys
import tempfile
import time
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
        assert b"FAILED" not in serial, serial[-900:]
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
    print(f"  full at {full} messages, slowest save {slowest / 1000} ms")
    with boot(image, "data-full", disk) as machine:
        read, _, took = wait(machine, rb"check read \d+ starts \d+ in \d+ us", 1800)
    assert read == full
    print(f"PASS full disk: read {read} messages back in {took / 1e6} s")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--target-dir")
    parser.add_argument("--rounds", type=int, default=12)
    parser.add_argument("--full", action="store_true")
    options = parser.parse_args()
    image = build.build("data", ["trace"], options.target_dir)
    with tempfile.TemporaryDirectory(prefix="los") as scratch:
        disk = Path(scratch) / "disk.img"
        check_unusable(image, disk)
        check_kills(image, disk, options.rounds)
        check_damage(image, disk)
        check_last(image, disk)
        if options.full:
            check_full(image, disk)


if __name__ == "__main__":
    main()
