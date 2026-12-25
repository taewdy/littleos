"""Read the digits of long messages from the screen, to notice any text that is lost.

The shapes are learnt from a calibration message on the same phone, whose picture a
person approves. Everything that is not a digit of that size is skipped, so test
texts carry numbered words. Pages are joined where their lines overlap.
"""

from itertools import groupby

from person import KEYPAD, TOUCH
from screen import Screen

# Below the name of the conversation and above the message field, inside a bubble.
# On-screen keys leave less room.
WINDOWS = {KEYPAD: (24, 126, 432, 530), TOUCH: (24, 126, 432, 260)}
# Nothing to write to a named sender, only a note at the bottom.
NO_REPLY = (24, 126, 432, 508)
INK = 0.35
# A digit is drawn in up to four variants, by its position within a pixel. Variants
# seen in calibration match exactly. An unseen one is within 0.085 of its kind,
# while different digits (3 and 8) are at least 0.11 apart.
CLOSE_ENOUGH = 0.09


def lines_of_shapes(screen: Screen, window):
    """Text lines from top to bottom, each a list of (x, shape)."""
    part = screen.crop(window)
    grey = part.pixels[1::3]
    rows = []
    for y in range(part.height):
        row = grey[y * part.width : (y + 1) * part.width]
        # The window starts inside the bubble but left of its text.
        paper = row[0]
        # Ink is as far from the paper as black from white, or nearly.
        inks = [min(abs(v - paper) / 180, 1.0) for v in row]
        # A long even stretch is the page beside a bubble, not writing.
        x = 0
        for _, run in groupby(row):
            length = len(list(run))
            if length > 40:
                inks[x : x + length] = [0.0] * length
            x += length
        rows.append(inks)
    lines, start = [], None
    for y, row in enumerate([*rows, [0.0]]):
        if max(row) > INK:
            start = y if start is None else start
        elif start is not None:
            # A line cut by the edge of the window cannot be read.
            if start > 0 and y < part.height:
                lines.append(shapes(rows[start:y]))
            start = None
    return lines


def shapes(rows):
    out, start, width = [], None, len(rows[0])
    for x in range(width + 1):
        inked = x < width and max(row[x] for row in rows) > INK
        if inked and start is None:
            start = x
        elif not inked and start is not None:
            cut = [tuple(row[start:x]) for row in rows]
            while max(cut[0]) <= INK:
                cut.pop(0)
            while max(cut[-1]) <= INK:
                cut.pop()
            out.append((start, tuple(cut)))
            start = None
    return out


def distance(a, b) -> float:
    """The mean difference of two shapes, or 1 if their sizes differ too much."""
    if abs(len(a) - len(b)) > 1 or abs(len(a[0]) - len(b[0])) > 2:
        return 1.0
    height, width = max(len(a), len(b)), max(len(a[0]), len(b[0]))
    best = 1.0
    for shift in range(-1, 2):
        total = 0.0
        for y in range(height):
            for x in range(width + 1):
                one = a[y][x] if y < len(a) and x < len(a[0]) else 0.0
                at = x + shift
                two = b[y][at] if y < len(b) and 0 <= at < len(b[0]) else 0.0
                total += abs(one - two)
        best = min(best, total / (height * width))
    return best


class Reader:
    def __init__(self, way):
        self.window, self.known = WINDOWS[way], []

    def learn(self, screen: Screen, digits: str):
        """The screen must show exactly these digits at the size to be read."""
        found = [s for line in lines_of_shapes(screen, WINDOWS[KEYPAD]) for _, s in line]
        tallest = max((len(s) for s in found), default=0)
        found = [s for s in found if len(s) >= tallest - 1]
        if len(found) != len(digits):
            raise AssertionError(f"Expected {len(digits)} digits, found {len(found)} shapes")
        self.known = sorted(set(zip(digits, found)))
        self._seen = {}
        for digit, shape in self.known:
            for other, unlike in self.known:
                if digit != other and distance(shape, unlike) < CLOSE_ENOUGH:
                    raise AssertionError(f"{digit} and {other} look the same")

    def digit(self, shape) -> str:
        # The phone draws the same shape again and again.
        if shape not in self._seen:
            near, digit = min((distance(shape, k), digit) for digit, k in self.known)
            self._seen[shape] = digit if near < CLOSE_ENOUGH else ""
        return self._seen[shape]

    def lines(self, screen: Screen) -> list[str]:
        """The digits of each line that has any."""
        found = (
            "".join(self.digit(shape) for _, shape in line)
            for line in lines_of_shapes(screen, self.window)
        )
        return [line for line in found if line]


def join_above(page: list[str], rest: list[str]) -> list[str]:
    """Put an earlier page before what was already read, where they overlap."""
    for count in range(min(len(page), len(rest)), 0, -1):
        if page[-count:] == rest[:count]:
            return page + rest[count:]
    # Pages may meet without a common line. Whoever compares the whole text with what
    # was sent notices a line that neither page shows.
    return page + rest


def read_conversation(phone, person, reader, limit=60, pages=None) -> str:
    """Scroll from the newest message to the oldest. Returns every digit, in order.

    Adds each screen to `pages`, for whoever wants to look for more than digits.
    """
    pages = [] if pages is None else pages
    before = phone.settled()
    if not person.by_touch and reader.window == NO_REPLY:
        # Without a field the name at the top has the focus, so go down first.
        for _ in range(limit):
            person.press("down")
            below = phone.show("moved down")
            if below == before:
                break
            before = below
    pages.append(before)
    text = reader.lines(before)
    still = 0
    for _ in range(limit):
        if person.by_touch:
            phone.drag((240, 180), (240, 270))
        else:
            person.press("up")
        after = phone.show("scrolled")
        if after == before:
            still += 1
            # The first press may only move the focus out of the field.
            if still == 2:
                return "".join(text)
            continue
        still = 0
        pages.append(after)
        page = reader.lines(after)
        if page and not set_within(page, text):
            text = join_above(page, text)
        before = after
    raise AssertionError(f"Still scrolling after {limit} steps")


def set_within(page, text) -> bool:
    """Whether the page only repeats lines already read, in order."""
    return any(text[at : at + len(page)] == page for at in range(len(text)))
