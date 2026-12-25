#!/usr/bin/env python3
"""Builds the LittleOS Sans and Mono outline data from pinned font releases.

    python3 -m venv VENV && VENV/bin/pip install fonttools==4.60.1
    VENV/bin/python -I crates/ui/font/convert.py DOWNLOAD_DIR          # rebuild
    VENV/bin/python -I crates/ui/font/convert.py DOWNLOAD_DIR --check  # compare

Source files are downloaded into DOWNLOAD_DIR if absent and must match the
checksums below. Output is deterministic. Sans comes from Pretendard (OFL.txt)
and Mono from NAVER's D2 Coding (OFL-mono.txt). Both are modified versions under
the SIL Open Font License 1.1, so they do not use the reserved names.

File layout, little endian:
    "LOSF" | u16 ranges | u16 glyphs | u16 kerns | i16 ascent | i16 descent | u16 0
    ranges  x (u32 first code point, u16 count, u16 first glyph)
    glyphs+1 x u32 bit-stream byte offset, from the start of the stream
    kerns   x (u16 left, u16 right, i16 adjust), sorted by left then right
    stream, most significant bit first, byte aligned per glyph:
        11 bits advance, 5 bits contours, then for each contour
        7 bits points, then for each point: 1 bit on-curve, dx, dy
        dx, dy: 2 bit class, then sign and 0 / 4 / 7 / 11 bits of magnitude
Units are 1/1024 em, y up. Curves are quadratic, as in TrueType.
"""
import hashlib
import pathlib
import struct
import sys
import urllib.request

from fontTools.ttLib import TTFont

PRETENDARD = (
    "https://raw.githubusercontent.com/orioncactus/pretendard/"
    "5c41199ea0024a9e0b2cb31735265056e5472d76"  # tag v1.3.9
    "/packages/pretendard/dist/public/static/alternative/"
)
D2CODING = (
    "https://raw.githubusercontent.com/naver/d2codingfont/"
    "48d294137e3b65158deef2f5846d2e335e43f92f"  # version 1.4.0
    "/fonts/ttf/"
)
SOURCES = {
    "Pretendard-Light.ttf": (PRETENDARD, "1ba73b22955754bb9ed6bbf7678416af647f90704e9064661f7924da578dad3e"),
    "Pretendard-Regular.ttf": (PRETENDARD, "6d0af5258997aec7354a6e340fc2325ba321c410ca48b3af858c8c3d6e92a324"),
    "Pretendard-SemiBold.ttf": (PRETENDARD, "5e1c548732af70873103066c16e1369b9a8a871f0b38c321a1d5bc73e43cea2d"),
    "D2Coding-Regular.ttf": (D2CODING, "9fd172f9433617ec29f71e1762a2904ea1cf04be957e430fa4559e54a9f382f1"),
}
TEXT = sorted(
    list(range(0x20, 0x7F)) + list(range(0xA0, 0x180)) + list(range(0x2010, 0x2028))
    + [0x2030, 0x2032, 0x2033, 0x2039, 0x203A, 0x203B, 0x20A9, 0x20AC, 0x2122, 0x2212]
    + list(range(0x2190, 0x219A)) + list(range(0x25A0, 0x2600))
    + [0x2605, 0x2606, 0x2661, 0x2665, 0x266A, 0x2713]
    + list(range(0x3001, 0x3003)) + list(range(0x3008, 0x3012)) + [0x30FB]
    + list(range(0x3131, 0x3164)) + [0x318D] + list(range(0xAC00, 0xD7A4))
)
OUTPUTS = {
    "littleos-sans-regular.bin": ("Pretendard-Regular.ttf", TEXT),
    "littleos-sans-semibold.bin": ("Pretendard-SemiBold.ttf", TEXT),
    "littleos-sans-clock.bin": ("Pretendard-Light.ttf", [ord(c) for c in " 0123456789:"]),
    "littleos-mono.bin": ("D2Coding-Regular.ttf", TEXT),
}
EM = 1024


class Bits:
    def __init__(self):
        self.value, self.count = 0, 0

    def put(self, value, width):
        assert 0 <= value < 1 << width, (value, width)
        self.value = self.value << width | value
        self.count += width

    def delta(self, value):
        size = abs(value)
        kind = 0 if size == 0 else 1 if size < 16 else 2 if size < 128 else 3
        self.put(kind, 2)
        if kind:
            self.put(value < 0, 1)
            self.put(size, (0, 4, 7, 11)[kind])

    def take(self):
        pad = -self.count % 8
        return (self.value << pad).to_bytes((self.count + pad) // 8, "big")


def kerning(font, wanted):
    """Horizontal pair kerning between the wanted glyph names."""
    if "GPOS" not in font:
        return {}
    table, pairs = font["GPOS"].table, {}
    used = {i for f in table.FeatureList.FeatureRecord if f.FeatureTag == "kern" for i in f.Feature.LookupListIndex}
    for index in sorted(used):
        seen = set()
        for sub in table.LookupList.Lookup[index].SubTable:
            sub = getattr(sub, "ExtSubTable", sub)
            if sub.LookupType != 2:
                continue
            for at, left in enumerate(sub.Coverage.glyphs):
                if left not in wanted:
                    continue
                if sub.Format == 1:
                    for record in sub.PairSet[at].PairValueRecord:
                        key = (left, record.SecondGlyph)
                        if record.SecondGlyph in wanted and key not in seen:
                            seen.add(key)
                            pairs[key] = getattr(record.Value1, "XAdvance", 0) or 0
                else:
                    row = sub.Class1Record[sub.ClassDef1.classDefs.get(left, 0)].Class2Record
                    for right in wanted:
                        key = (left, right)
                        if key not in seen:
                            seen.add(key)
                            value = row[sub.ClassDef2.classDefs.get(right, 0)].Value1
                            pairs[key] = getattr(value, "XAdvance", 0) or 0
    return pairs


def convert(path, points):
    font = TTFont(path)
    glyf, cmap, metrics = font["glyf"], font.getBestCmap(), font["hmtx"]
    upem = font["head"].unitsPerEm
    scale = lambda v: (round(v) * EM * 2 + upem) // (upem * 2)
    codes = [c for c in points if c in cmap]
    ranges = []
    for glyph, code in enumerate(codes):
        if ranges and ranges[-1][0] + ranges[-1][1] == code:
            ranges[-1][1] += 1
        else:
            ranges.append([code, 1, glyph])
    offsets, stream = [], bytearray()
    for code in codes:
        offsets.append(len(stream))
        glyph = glyf[cmap[code]]
        bits = Bits()
        bits.put(scale(metrics[cmap[code]][0]), 11)
        if glyph.numberOfContours == 0:
            bits.put(0, 5)
            stream += bits.take()
            continue
        coords, ends, flags = glyph.getCoordinates(glyf)
        bits.put(len(ends), 5)
        x = y = start = 0
        for end in ends:
            bits.put(end + 1 - start, 7)
            for (px, py), flag in zip(coords[start:end + 1], flags[start:end + 1]):
                px, py = scale(px), scale(py)
                bits.put(flag & 1, 1)
                bits.delta(px - x)
                bits.delta(py - y)
                x, y = px, py
            start = end + 1
        stream += bits.take()
    offsets.append(len(stream))
    # Kerning matters between Latin letters; Hangul is set on a fixed advance.
    names = {cmap[c]: i for i, c in enumerate(codes) if c < 0x7F}
    kerns = sorted(
        (names[left], names[right], scale(value))
        for (left, right), value in kerning(font, names).items()
        if abs(scale(value)) >= 6
    )
    out = b"LOSF" + struct.pack(
        "<HHHhhH", len(ranges), len(codes), len(kerns),
        scale(font["hhea"].ascent), scale(font["hhea"].descent), 0)
    out += b"".join(struct.pack("<IHH", *r) for r in ranges)
    out += struct.pack(f"<{len(offsets)}I", *offsets)
    out += b"".join(struct.pack("<HHh", *k) for k in kerns)
    return out + bytes(stream)


def main():
    if len(sys.argv) not in (2, 3) or sys.argv[1].startswith("-") or sys.argv[2:] not in ([], ["--check"]):
        raise SystemExit(__doc__)
    folder, check = pathlib.Path(sys.argv[1]), bool(sys.argv[2:])
    folder.mkdir(parents=True, exist_ok=True)
    for name, (base, expected) in SOURCES.items():
        path = folder / name
        if not path.exists():
            with urllib.request.urlopen(base + name) as reply:
                path.write_bytes(reply.read())
        actual = hashlib.sha256(path.read_bytes()).hexdigest()
        if actual != expected:
            sys.exit(f"{path}: checksum {actual}, expected {expected}")
    here = pathlib.Path(__file__).resolve().parent
    for name, (source, points) in OUTPUTS.items():
        data = convert(folder / source, points)
        if check:
            if (here / name).read_bytes() != data:
                sys.exit(f"{name} differs from its source")
        else:
            (here / name).write_bytes(data)
        print(name, len(data), hashlib.sha256(data).hexdigest())


if __name__ == "__main__":
    main()
