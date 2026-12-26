"""Work out what a real disk could hold after power is lost.

Killing QEMU does not lose writes the guest forgot to flush, because the host
still has them. QEMU's blklogwrites driver records each write and flush in
order. Replaying only what was flushed shows a missing flush.
Format: block/blklogwrites.c at QEMU v11.1.4.
"""

import json
import random
import struct
from dataclasses import dataclass
from pathlib import Path

MAGIC = 0x6A736677736872
FLUSH, FUA, DISCARD = 1, 2, 4
SECTOR = 512


@dataclass(frozen=True)
class Entry:
    sector: int
    sectors: int
    flags: int
    data: bytes


def read_log(raw: bytes) -> list[Entry]:
    if len(raw) < SECTOR:
        return []
    magic, version, _, size = struct.unpack_from("<QQQI", raw)
    # Before the first flush QEMU has not written the header yet.
    if any(raw[:28]) and (magic, version, size) != (MAGIC, 1, SECTOR):
        raise ValueError("Not a 512-byte block write log")
    # The header's count is only refreshed on a flush, so read to the end instead.
    entries, at = [], SECTOR
    while at + SECTOR <= len(raw):
        sector, sectors, flags, _ = struct.unpack_from("<QQQQ", raw, at)
        if not sectors and not flags:
            break
        size = 0 if flags & (FLUSH | DISCARD) else sectors * SECTOR
        data = raw[at + SECTOR : at + SECTOR + size]
        if len(data) < size:
            break  # QEMU was killed while logging this one.
        entries.append(Entry(sector, sectors, flags, data))
        at += SECTOR + size
    return entries


def after_power_loss(
    base: bytes, entries: list[Entry], seed: int | None = None, tear: bool = True
) -> bytes:
    """The disk with everything flushed, and unflushed writes lost.

    With a seed, a random selection of unflushed sectors survives instead, in
    any order, as a disk with a volatile cache is allowed to do.
    """
    last = max((i for i, e in enumerate(entries) if e.flags & FLUSH), default=-1)
    disk = bytearray(base)
    for index, entry in enumerate(entries):
        if index <= last or entry.flags & FUA:
            _apply(disk, entry)
    if seed is None:
        return bytes(disk)
    rng = random.Random(seed)
    loose = [
        Entry(entry.sector + i, 1, 0, entry.data[i * SECTOR : (i + 1) * SECTOR])
        for entry in entries[last + 1 :]
        if entry.data and not entry.flags & FUA
        for i in range(entry.sectors)
    ]
    survivors = [entry for entry in loose if rng.random() < 0.5]
    if tear and survivors:
        # The last sector may be written by halves on a disk without that guarantee.
        entry = survivors[-1]
        old = disk[entry.sector * SECTOR :][:SECTOR]
        cut = rng.randrange(1, SECTOR)
        survivors[-1] = Entry(entry.sector, 1, 0, entry.data[:cut] + bytes(old[cut:]))
    for entry in survivors:
        _apply(disk, entry)
    return bytes(disk)


def _apply(disk: bytearray, entry: Entry):
    start = entry.sector * SECTOR
    if entry.data:
        disk[start : start + len(entry.data)] = entry.data


def logged_disk(disk: Path, log: Path, read_speed: int | None = None) -> list[str]:
    """QEMU options for a disk node named `disk` that records to a fresh log.

    `read_speed` in bytes a second makes it as slow as a poor flash chip, so that a
    test does not depend on how busy this machine is.
    """
    log.write_bytes(b"")
    names = [str(path.resolve()).replace(",", ",,") for path in (disk, log)]
    source, slow = "image", []
    if read_speed:
        group = {"qom-type": "throttle-group", "id": "speed", "limits": {"bps-read": read_speed}}
        source = "slowed"
        slow = [
            "-object", json.dumps(group),
            "-blockdev", "driver=throttle,throttle-group=speed,file=image,node-name=slowed",
        ]  # fmt: skip
    return [
        "-blockdev", f"driver=file,filename={names[0]},node-name=image",
        *slow,
        "-blockdev", f"driver=file,filename={names[1]},node-name=writes",
        "-blockdev", f"driver=blklogwrites,file={source},log=writes,node-name=disk",
    ]  # fmt: skip


def flip_bit(disk: bytes, sector: int, bit: int) -> bytes:
    """Damage one sector as a failing chip might, leaving everything else alone."""
    if not 0 <= bit < SECTOR * 8 or not 0 <= sector < len(disk) // SECTOR:
        raise ValueError("Outside the disk")
    out = bytearray(disk)
    out[sector * SECTOR + bit // 8] ^= 1 << bit % 8
    return bytes(out)
