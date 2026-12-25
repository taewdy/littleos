"""The reader must notice lost, repeated and reordered text. The phone here is drawn."""

import unittest
from types import SimpleNamespace

from disk import SECTOR, flip_bit
from person import KEYPAD, TOUCH, taps
from reading import WINDOWS, Reader, join_above, lines_of_shapes, read_conversation
from screen import Screen
from sheet import DIGITS, compose, half, write_sheets

# The digits of contact sheets, with those that differ in one dot made clearer.
SHAPES = DIGITS | {"6": "44757", "8": "72727", "9": "77711"}
PAPER, INK, PAGE = 231, 20, 244
DOT, LINE = 3, 40


def draw(lines, offset=0, dark=False, stray=None, bubble=368):
    """Text lines at the given scroll offset, as blocks of dots in a bubble."""
    pixels = bytearray([PAGE]) * (480 * 800)
    paper, ink = (INK, 250) if dark else (PAPER, INK)
    x0, y0, width, height = WINDOWS[KEYPAD]
    for y in range(max(y0, y0 + 4 - offset), min(y0 + height, y0 + 4 - offset + LINE * len(lines))):
        pixels[y * 480 + 12 : y * 480 + 12 + bubble] = bytes([paper]) * bubble
    for row, line in enumerate(lines):
        for column, digit in enumerate(line):
            for dy, bits in enumerate(SHAPES[digit]):
                for dx in range(3):
                    if not int(bits) >> (2 - dx) & 1:
                        continue
                    for y in range(DOT):
                        at = y0 + 12 - offset + row * LINE + dy * DOT + y
                        if y0 <= at < y0 + height:
                            x = x0 + 6 + column * 14 + dx * DOT
                            pixels[at * 480 + x : at * 480 + x + DOT] = bytes([ink]) * DOT
    if stray:
        x, y = stray
        for at in range(y, y + 9):
            pixels[at * 480 + x : at * 480 + x + 9] = bytes([INK]) * 9
    return Screen(480, 800, bytes(v for p in pixels for v in (p, p, p)))


class DrawnPhone:
    """Scrolls through lines, showing thirteen at a time."""

    def __init__(self, lines, step=160):
        self.lines, self.step, self.pages = lines, step, []
        self.most = max(0, len(lines) * LINE - 13 * LINE)
        self.offset = self.most

    def settled(self):
        return draw(self.lines, self.offset)

    def show(self, _):
        return self.settled()

    def move(self, *_):
        self.offset = max(0, self.offset - self.step)

    drag = press = move


class Reading(unittest.TestCase):
    def setUp(self):
        self.reader = Reader(KEYPAD)
        self.reader.learn(draw(["0123456789", "9876543210"]), "01234567899876543210")

    def read(self, lines, step=160, way=KEYPAD):
        phone = DrawnPhone(lines, step)
        person = SimpleNamespace(by_touch=way == TOUCH, press=phone.press)
        return read_conversation(phone, person, self.reader)

    def test_one_screen(self):
        lines = ["001002003", "004005"]
        for dark in (False, True):
            # The page beside a narrow bubble must not pass for its paper.
            for bubble in (170, 250, 368):
                screen = draw(lines, dark=dark, bubble=bubble)
                self.assertEqual(self.reader.lines(screen), lines)
        self.assertEqual(self.reader.lines(draw([])), [])

    def test_a_mark_that_is_no_digit_is_left_out(self):
        screen = draw(["12"], stray=(200, 140))
        self.assertEqual(self.reader.lines(screen), ["12"])

    def test_long_text_is_read_whole_in_both_ways(self):
        lines = [f"{n:03d}{n + 1:03d}" for n in range(1, 80, 2)]
        for way in (KEYPAD, TOUCH):
            self.assertEqual(self.read(lines, way=way), "".join(lines))

    def test_lost_repeated_and_swapped_lines_change_the_result(self):
        lines = [f"{n:03d}{n + 1:03d}" for n in range(1, 80, 2)]
        wanted = "".join(lines)
        for wrong in (lines[:9] + lines[10:], lines[:-1], lines[1:],
                      lines[:9] + lines[8:], lines[:4] + [lines[5], lines[4]] + lines[6:]):  # fmt: skip
            self.assertNotEqual(self.read(wrong), wanted)

    def test_scrolling_past_unseen_lines_shows_as_lost_text(self):
        lines = [f"{n:03d}{n + 1:03d}" for n in range(1, 80, 2)]
        shown = self.read(lines, step=14 * LINE)
        self.assertNotEqual(shown, "".join(lines))
        self.assertLess(len(shown), len("".join(lines)))

    def test_learning_needs_the_whole_calibration(self):
        with self.assertRaisesRegex(AssertionError, "Expected 10 digits"):
            Reader(KEYPAD).learn(draw(["012345678"]), "0123456789")

    def test_remembered_shapes_never_give_a_stale_or_wrong_digit(self):
        every = "0123456789" * 2
        for _ in range(2):
            # The second time everything comes from memory.
            self.assertEqual(self.reader.lines(draw([every])), [every])
        # Learning again forgets: here the same shapes are said to mean others.
        self.reader.learn(draw(["0123456789"]), "1234567890")
        self.assertEqual(self.reader.lines(draw([every])), ["1234567890" * 2])
        # Another reader shares nothing.
        other = Reader(KEYPAD)
        other.learn(draw(["0123456789"]), "0123456789")
        self.assertEqual(other.lines(draw([every])), [every])

    def test_memory_agrees_with_a_reader_that_has_none(self):
        """One changed dot must be judged afresh, not taken for its neighbour."""
        shapes = [shape for _, shape in lines_of_shapes(draw(["0123456789"]), WINDOWS[KEYPAD])[0]]
        for shape in shapes:
            self.reader.digit(shape)
        for shape in shapes:
            for y in range(0, len(shape), DOT):
                for x in range(0, len(shape[0]), DOT):
                    changed = tuple(
                        tuple(
                            1.0 - v if y <= j < y + DOT and x <= i < x + DOT else v
                            for i, v in enumerate(row)
                        )
                        for j, row in enumerate(shape)
                    )
                    fresh = Reader(KEYPAD)
                    fresh.known, fresh._seen = self.reader.known, {}
                    self.assertEqual(self.reader.digit(changed), fresh.digit(changed))

    def test_joining(self):
        self.assertEqual(join_above(["1", "2", "3"], ["2", "3", "4"]), ["1", "2", "3", "4"])
        self.assertEqual(join_above(["1"], []), ["1"])
        # Without a common line nothing is invented to fill the gap.
        self.assertEqual(join_above(["1"], ["3"]), ["1", "3"])


class Helpers(unittest.TestCase):
    def test_strokes(self):
        self.assertEqual(taps("pat"), "728")
        self.assertEqual(taps("hello no"), "4433555 555666#66 666")

    def test_flipping_one_bit(self):
        disk = bytes(3 * SECTOR)
        damaged = flip_bit(disk, 1, 9)
        self.assertEqual(sum(bin(octet).count("1") for octet in damaged), 1)
        self.assertEqual(damaged[SECTOR + 1], 2)
        self.assertEqual(flip_bit(damaged, 1, 9), disk)
        for sector, bit in ((3, 0), (0, SECTOR * 8), (-1, 0)):
            with self.assertRaises(ValueError):
                flip_bit(disk, sector, bit)

    def test_contact_sheets(self):
        import tempfile
        from pathlib import Path

        self.assertEqual(half(draw(["1"])).width, 240)
        self.assertEqual(compose([(12, half(draw(["1"])))]).width, 4 * 264)
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            for name, lines in (("a", ["1"]), ("b", ["1"]), ("c", ["2"])):
                (root / f"{name}.png").write_bytes(draw(lines).png())
            self.assertEqual(write_sheets(root, root / "sheets"), 2)
            self.assertEqual(write_sheets(root, root / "sheets"), 2)
            self.assertIn("a.png, b.png", (root / "sheets/index.txt").read_text())


if __name__ == "__main__":
    unittest.main()
