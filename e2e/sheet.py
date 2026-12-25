"""Join many screens into a few numbered pictures, for a person to review.

    python3 sheet.py FOLDER [--output FOLDER]

Identical screens appear once. index.txt says which files each number stands for.
"""

import argparse
from pathlib import Path

from screen import Screen

COLUMNS, ROWS, GAP = 4, 2, 24
# 3 x 5 dots, one row per character, drawn four times larger.
DIGITS = {
    "0": "75557", "1": "26227", "2": "71747", "3": "71717", "4": "55711",
    "5": "74717", "6": "74757", "7": "71111", "8": "75757", "9": "75717",
}  # fmt: skip


def half(screen: Screen) -> Screen:
    """Average each 2 x 2 block, so small text stays readable."""
    stride, out = screen.width * 3, bytearray()
    for y in range(0, screen.height - 1, 2):
        top = screen.pixels[y * stride : (y + 1) * stride]
        low = screen.pixels[(y + 1) * stride : (y + 2) * stride]
        row = bytearray(screen.width // 2 * 3)
        for c in range(3):
            row[c::3] = bytes(
                (a + b + d + e) >> 2
                for a, b, d, e in zip(
                    top[c::6], top[c + 3 :: 6], low[c::6], low[c + 3 :: 6]
                )
            )
        out += row
    return Screen(screen.width // 2, screen.height // 2, bytes(out))


def compose(numbered: list[tuple[int, Screen]]) -> Screen:
    """Lay out up to COLUMNS x ROWS screens with their numbers above them."""
    cell_w = max(s.width for _, s in numbered) + GAP
    cell_h = max(s.height for _, s in numbered) + GAP + 28
    width, height = cell_w * COLUMNS, cell_h * -(-len(numbered) // COLUMNS)
    pixels = bytearray(b"\x60" * (width * height * 3))
    for index, (number, screen) in enumerate(numbered):
        x, y = index % COLUMNS * cell_w + GAP // 2, index // COLUMNS * cell_h + 28
        for row in range(screen.height):
            start = ((y + row) * width + x) * 3
            pixels[start : start + screen.width * 3] = screen.pixels[
                row * screen.width * 3 : (row + 1) * screen.width * 3
            ]
        for place, digit in enumerate(str(number)):
            for row, bits in enumerate(DIGITS[digit]):
                for column in range(3):
                    if int(bits) >> (2 - column) & 1:
                        for line in range(4):
                            at = (y - 24 + row * 4 + line) * width
                            at += x + place * 16 + column * 4
                            pixels[at * 3 : at * 3 + 12] = b"\xff" * 12
    return Screen(width, height, bytes(pixels))


def write_sheets(folder: Path, output: Path) -> int:
    """Return the number of different screens."""
    unique: dict[bytes, list[str]] = {}
    for path in sorted(folder.rglob("*.png")):
        if output not in path.parents:
            unique.setdefault(path.read_bytes(), []).append(
                str(path.relative_to(folder))
            )
    output.mkdir(parents=True, exist_ok=True)
    for old in output.glob("sheet-*.png"):
        old.unlink()
    lines, per_sheet = [], COLUMNS * ROWS
    entries = list(enumerate(unique.items(), 1))
    for start in range(0, len(entries), per_sheet):
        group = entries[start : start + per_sheet]
        name = f"sheet-{start // per_sheet + 1:02d}.png"
        sheet = compose([(n, half(Screen.from_png(data))) for n, (data, _) in group])
        (output / name).write_bytes(sheet.png())
        lines += [f"{n}  {name}  {', '.join(names)}" for n, (_, names) in group]
    (output / "index.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return len(entries)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("folder", type=Path)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    output = args.output or args.folder / "sheets"
    print(f"{write_sheets(args.folder, output)} different screens, see {output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
