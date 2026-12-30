"""Uses the phone by keypad alone or by touch alone, going by its visible layout.

Positions are of the large text size, which is the default, 480 x 800, from docs/architecture/interface.md
and from looking at the screens. Nothing here knows whether an action worked.
"""

import time

from disk import FLUSH, read_log

# Parts of the screen that show the time of day or a running count.
CLOCK = (386, 0, 94, 44)
HOME_CLOCK = (0, 88, 480, 130)
DURATION = (0, 232, 480, 76)
# To watch only the title of a screen, as when waiting for the next one.
BELOW_TITLE = (0, 124, 480, 676)
# First rows of lists, of a person, and of location sharing. Rows are 92 high.
LIST, PERSON, SHARING = 174, 230, 366

KEYPAD, TOUCH = "keypad", "touch"
WAYS = (KEYPAD, TOUCH)
HOME = ("phone", "messages", "contacts", "settings")
SETTINGS = ("language", "text size", "appearance", "24-hour clock", "time zone", "sharing")
APPEARANCES = ("light", "dark", "terminal")
# A pause ends one letter when the next is on the same key.
LETTER_PAUSE = 1.2
LETTERS = {
    letter: key * (at + 1)
    for key, group in zip("23456789", "abc def ghi jkl mno pqrs tuv wxyz".split())
    for at, letter in enumerate(group)
} | {" ": "#"}  # fmt: skip


def taps(text: str) -> str:
    """Keypad strokes for simple English, with a space for each pause."""
    out = ""
    for letter in text.lower():
        strokes = LETTERS[letter]
        out += " " * (out[-1:] == strokes[0]) + strokes
    return out


class Person:
    def __init__(self, phone, way):
        if way not in WAYS:
            raise ValueError(way)
        self.phone, self.way, self.by_touch = phone, way, way == TOUCH

    def tap(self, x, y, hold=0.05):
        if not self.by_touch:
            raise RuntimeError("This person only uses the keypad")
        self.phone.touch(x, y, hold)

    def press(self, *keys, hold=0.05):
        if self.by_touch:
            raise RuntimeError("This person only uses the screen")
        self.phone.press(*keys, hold=hold)

    # Moving about

    def back(self, times=1):
        for _ in range(times):
            self.tap(360, 764) if self.by_touch else self.press("back")
            self.phone.settled()

    def left_label(self):
        """The action written at the bottom left."""
        self.tap(120, 764) if self.by_touch else self.press("soft left")
        self.phone.settled()

    def open(self, name):
        """From the home screen."""
        at = HOME.index(name)
        if self.by_touch:
            self.tap(240, 398 + 92 * at)
        else:
            self.press(*["up"] * 3, *["down"] * at, "select")
        self.phone.settled()

    def row(self, at, first=LIST):
        """Choose a row of a list that has just opened, counted from 0."""
        if self.by_touch:
            self.tap(240, first + 92 * at)
        else:
            self.press(*["down"] * at, "select")
        self.phone.settled()

    def top(self):
        """Put the focus on the first row. A finger needs no focus."""
        if not self.by_touch:
            self.press(*["up"] * 6)

    def confirm(self, y=234):
        """The safe answer has the focus, so agreeing takes a deliberate move."""
        self.tap(240, y) if self.by_touch else self.press("up", "select")
        self.phone.settled()

    # Writing

    def strokes(self, text):
        """Twelve-key strokes. A space waits, `#` writes a space."""
        for key in text:
            if key == " ":
                time.sleep(LETTER_PAUSE)
            elif self.by_touch:
                at = "123456789*0#".index(key)
                self.tap(60 + 120 * (at % 3), 495 + 66 * (at // 3))
            else:
                self.press(key)

    def dial(self, number):
        """From the home screen, as far as the number being on the screen."""
        if self.by_touch:
            self.open("phone")
            self.row(0)
            for key in number:
                at = "123456789*0#".index(key)
                self.tap(80 + 160 * (at % 3), 268 + 92 * (at // 3))
        else:
            self.press(*number)

    def call(self):
        self.tap(180, 640) if self.by_touch else self.press("call")

    def next_field(self):
        """From a contact's name to its number."""
        self.tap(200, 310) if self.by_touch else self.press("select")

    def save(self):
        """From a contact's number. May still be saving afterwards."""
        self.left_label()

    def send(self):
        """The arrow beside the message field, with the on-screen keys showing or not."""
        self.tap(428, 416) if self.by_touch else self.press("select", "select")

    def new_contact(self, name, number):
        """From the home screen and back to it."""
        self.open("contacts")
        self.row(0)
        self.strokes(taps(name))
        self.next_field()
        self.strokes(number)
        form = self.phone.settled()
        self.save()
        # The list comes back only once the contact is stored.
        self.phone.changed_from(form, [CLOCK, BELOW_TITLE], timeout=12)
        self.back()

    def appearance(self, name):
        """From the top of the settings and back to them."""
        self.row(2)
        self.tap(240, LIST + 92 * APPEARANCES.index(name)) if self.by_touch else self.press(
            "up", "up", *["down"] * APPEARANCES.index(name), "select"
        )
        self.phone.settled()

    # Location sharing, once it is on: people, how often, stop, send now.

    def stop_sharing(self):
        if self.by_touch:
            self.phone.tap_label("Stop sharing", (240, 581))
        else:
            self.press(*["up"] * 4, "down", "down", "select")

    def send_location_now(self):
        if self.by_touch:
            self.phone.tap_label("Send now", (240, 664))
        else:
            self.press(*["up"] * 4, "down", "down", "down", "select")

    # Calls. Buttons are stacked from the bottom, ending always lowest.

    # Input is ignored for 400 ms after an incoming call takes the screen, and nobody
    # reacts to it faster than that. Ending one's own call works at every moment.

    def answer(self):
        time.sleep(0.5)
        self.tap(240, 636) if self.by_touch else self.press("call")

    def decline(self):
        time.sleep(0.5)
        self.end_call()

    def end_call(self):
        self.tap(240, 732) if self.by_touch else self.press("end")


def home_picture(phone, references, name, *says, timeout=8.0, never=()):
    """The home screen, with the focus put on its first row to be comparable."""
    phone.press("up", "up", "up")
    says = ("Contacts", "Settings", *says)
    phone.look(references, name, says, [CLOCK, HOME_CLOCK], timeout, never)


def ready(phone):
    """Switch on, and wait until the phone has set up its modem and drawn its home."""
    mark = phone.record.mark()
    phone.switch_on()
    # The last command of the start sequence in docs/architecture/modem.md.
    phone.record.wait("command", 40, since=mark, text="AT+CLCC")
    phone.first_picture()


def disk_is_open(phone) -> bool:
    """Whether a new or damaged disk is ready. Opening ends with writing to it and making
    that durable, and writes nothing before (storage-format.md)."""
    return any(entry.flags & FLUSH for entry in read_log(phone.disk_log.read_bytes()))


def ready_to_send(phone):
    """As `ready`, for a new phone, and wait until it can store things.

    Until then it refuses to send (modem.md), which `early_sms` tests by itself.
    """
    ready(phone)
    deadline = time.monotonic() + 60
    while not disk_is_open(phone):
        phone.check()
        if time.monotonic() > deadline:
            raise AssertionError("The disk was not open within a minute")
        time.sleep(0.05)


def by_both(cases):
    """Each case by keypad alone and by touch alone."""
    return [(case, way) for case in cases for way in WAYS]
