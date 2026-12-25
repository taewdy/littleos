"""Look at the phone's screen from outside, as pixels."""

import struct
import zlib
from dataclasses import dataclass
from pathlib import Path

Region = tuple[int, int, int, int]  # x, y, width, height


@dataclass(frozen=True)
class Screen:
    width: int
    height: int
    pixels: bytes  # RGB, no padding

    @classmethod
    def from_ppm(cls, data: bytes) -> "Screen":
        fields = data.split(maxsplit=4)
        if len(fields) < 4 or fields[0] != b"P6" or fields[3] != b"255":
            raise ValueError("Not a binary 8-bit PPM")
        width, height = int(fields[1]), int(fields[2])
        pixels = data[-width * height * 3 :]
        header = b"P6\n%d %d\n255\n" % (width, height)
        if data != header + pixels:
            raise ValueError("Unexpected PPM header or size")
        return cls(width, height, pixels)

    def png(self) -> bytes:
        stride = self.width * 3
        rows = b"".join(
            b"\0" + self.pixels[y * stride : (y + 1) * stride]
            for y in range(self.height)
        )
        header = struct.pack(">IIBBBBB", self.width, self.height, 8, 2, 0, 0, 0)
        return (
            b"\x89PNG\r\n\x1a\n"
            + _chunk(b"IHDR", header)
            + _chunk(b"IDAT", zlib.compress(rows, 6))
            + _chunk(b"IEND", b"")
        )

    @classmethod
    def from_png(cls, data: bytes) -> "Screen":
        """Read only the plain form written by png()."""
        width, height, *form = struct.unpack(">IIBBBBB", data[16:29])
        at, body = 8, b""
        while at < len(data):
            (size,) = struct.unpack_from(">I", data, at)
            if data[at + 4 : at + 8] == b"IDAT":
                body += data[at + 8 : at + 8 + size]
            at += 12 + size
        rows, stride = zlib.decompress(body), width * 3 + 1
        if form != [8, 2, 0, 0, 0] or len(rows) != stride * height or any(rows[::stride]):
            raise ValueError("Reference images must be saved by the tester itself")
        pixels = b"".join(rows[i + 1 : i + stride] for i in range(0, len(rows), stride))
        return cls(width, height, pixels)

    def crop(self, region: Region) -> "Screen":
        x, y, width, height = region
        if min(region) < 0 or x + width > self.width or y + height > self.height:
            raise ValueError(f"{region} is outside the screen")
        rows = (
            self.pixels[(row * self.width + x) * 3 :][: width * 3]
            for row in range(y, y + height)
        )
        return Screen(width, height, b"".join(rows))

    def without(self, regions: list[Region]) -> "Screen":
        """Paint regions black, to leave out a clock or a cursor."""
        pixels = bytearray(self.pixels)
        for x, y, width, height in regions:
            for row in range(max(y, 0), min(y + height, self.height)):
                start = (row * self.width + max(x, 0)) * 3
                end = (row * self.width + min(x + width, self.width)) * 3
                pixels[start:end] = bytes(max(end - start, 0))
        return Screen(self.width, self.height, bytes(pixels))

    def difference(self, other: "Screen", tolerance: int = 0) -> int:
        """Count pixels where any colour differs by more than the tolerance."""
        if (self.width, self.height) != (other.width, other.height):
            return max(self.width * self.height, other.width * other.height)
        count, stride = 0, self.width * 3
        for start in range(0, len(self.pixels), stride):
            mine = self.pixels[start : start + stride]
            theirs = other.pixels[start : start + stride]
            if mine != theirs:
                over = [abs(a - b) > tolerance for a, b in zip(mine, theirs)]
                count += sum(map(any, zip(over[::3], over[1::3], over[2::3])))
        return count

    def dark(self) -> bool:
        """Whether most of it is dark."""
        grey = self.pixels[1::3]
        return sum(grey) < 128 * len(grey)

    def blank(self) -> bool:
        return self.pixels == self.pixels[:3] * (self.width * self.height)


def _chunk(kind: bytes, body: bytes) -> bytes:
    return (
        struct.pack(">I", len(body))
        + kind
        + body
        + struct.pack(">I", zlib.crc32(kind + body))
    )


class References:
    """Approved pictures. A missing or changed picture fails until a person approves it."""

    def __init__(self, folder: Path, approve: bool = False):
        self.folder, self.approve = folder, approve
        self.used = set()

    def matches(self, name, screen, ignore=(), tolerance=8) -> bool:
        path = self.folder / f"{name}.png"
        if not path.exists() or (self.approve and name not in self.used):
            return False
        approved = Screen.from_png(path.read_bytes()).without(ignore)
        return approved.difference(screen.without(ignore), tolerance) == 0

    def check(
        self,
        name: str,
        screen: Screen,
        evidence: Path,
        ignore: list[Region] = (),
        tolerance: int = 8,
        allowed: int = 0,
    ):
        path = self.folder / f"{name}.png"
        # The same name must mean the same screen, even while collecting candidates.
        first, _ = name not in self.used, self.used.add(name)
        if self.approve and first:
            self.folder.mkdir(parents=True, exist_ok=True)
            path.write_bytes(screen.png())
            return
        evidence.mkdir(parents=True, exist_ok=True)
        actual = evidence / f"{name}.actual.png"
        actual.write_bytes(screen.png())
        if not path.exists():
            raise AssertionError(f"No approved picture for {name!r}, look at {actual}")
        approved = Screen.from_png(path.read_bytes()).without(ignore)
        changed = approved.difference(screen.without(ignore), tolerance)
        if changed > allowed:
            raise AssertionError(
                f"{changed} pixels differ from {path}, at most {allowed} may. See {actual}"
            )
