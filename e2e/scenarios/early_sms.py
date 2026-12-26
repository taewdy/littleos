"""MSG-001, REL-001: a text that comes while the phone starts is neither lost nor late."""

import json
import threading
import time
from dataclasses import dataclass
from pathlib import Path

import words
from disk import FLUSH, after_power_loss, flip_bit, read_log
from person import KEYPAD, Person, ready
from scenarios.damage import sector_of

SENT = ("before switching on", "as the modem is ready", "a second later")
DISKS = ("fresh", "damaged")
SENDER, EARLIER = "+15550199", "+15550122"
# Contains the words that sector_of looks for, so that they can be damaged.
LOST, TEXT = "two 333 444", "Hello early"

# Bytes a second. The second takes longer to open than any modem waits, which is under
# 20 s (modem.md), since a new disk of 64 MiB is read whole.
SPEEDS = {8_000_000: "slow", 3_000_000: "very slow"}

# Longest acceptable time until the modem gets the acknowledgement, counted from when it
# had the text or, if later, from when the disk was open. The data service then notifies
# everyone at once (storage-format.md), and the phone service saves the text again as soon
# as it hears that (modem.md, "SMS"). So there is only a second for the dialogue.
ACKNOWLEDGED_WITHIN = 1.0
# If the modem gave up before that, it is asked for the text again, but not within 2 s of
# the last such request.
AFTER_GIVING_UP = ACKNOWLEDGED_WITHIN + 2.0


@dataclass(frozen=True)
class Early:
    name: str
    disk: str
    speed: int | None
    sent: str


def cases(dataset: Path) -> list[Early]:
    data = json.loads(dataset.read_text(encoding="utf-8"))
    if not (set(data["disks"]) <= set(DISKS) and set(data["sent"]) <= set(SENT)):
        raise ValueError("Unknown disk or moment")
    if not set(data["read_speeds"]) <= {None, *SPEEDS}:
        raise ValueError("Unknown speed")
    return [
        Early(f"{disk} disk{', ' + SPEEDS[speed] if speed else ''}, text {sent}", disk, speed, sent)
        for disk in data["disks"]
        for speed in data["read_speeds"]
        for sent in data["sent"]
    ]


def scenario(phone, case: Early, references) -> None:
    """Given a phone whose disk is new or was damaged, and may be slow
    When a text arrives while the phone is starting and still opens its disk
    Then the phone acknowledges it soon after the disk is open
    And shows it, once.
    """
    if case.disk == "damaged":
        damage_a_text(phone)
    phone.disk_speed = case.speed
    mark = phone.record.mark()
    if case.sent == SENT[0]:
        phone.modem.deliver_sms(SENDER, TEXT)
    with DiskOpened(phone) as disk:
        phone.record.wait("command", 40, since=mark, text="AT+CLCC")
        if case.sent != SENT[0]:
            time.sleep(case.sent == SENT[2])
            phone.modem.deliver_sms(SENDER, TEXT)
        pushed = phone.record.wait("pushed", 10, since=mark, what="sms")
        done = phone.record.wait("sms_acknowledged", 120, since=mark, number=SENDER)
        stored = after_power_loss(b"", read_log(phone.disk_log.read_bytes()))
    if TEXT.encode() not in stored:
        raise AssertionError("The text was acknowledged before it was safe on the disk")
    gave_up = bool(phone.record.find("sms_unacknowledged", since=mark))
    judge(phone, pushed.at, disk.at, done.at, gave_up)
    if case.speed and not (disk.at and pushed.at < disk.at):
        raise AssertionError("The disk was open before the text came, so nothing was tested")
    then_shown_once(phone, case, mark)


def judge(phone, pushed, opened, acknowledged, gave_up=False):
    limit = AFTER_GIVING_UP if gave_up else ACKNOWLEDGED_WITHIN
    phone.measurements["the text came while the disk was opening"] = (
        "yes" if opened and pushed < opened else "no"
    )
    took = acknowledged - max(pushed, opened or 0)
    # The disk is looked at 20 times a second, so it may be seen to open a little late.
    if took < -0.5:
        raise AssertionError(f"The text was acknowledged {-took:.1f} s before the disk was open")
    phone.measurements["text there and disk open, to acknowledgement"] = took
    if gave_up:
        phone.measurements["the modem gave up waiting"] = "yes"
    if took > limit:
        raise AssertionError(
            f"The text was acknowledged {took:.0f} s after the disk was open, "
            f"at most {limit:.0f} s is promised"
        )


class DiskOpened:
    """Switches on, and notes when a new or damaged disk is first made durable.

    Both are written to at the end of opening (storage-format.md), and not before.
    """

    def __init__(self, phone):
        self.phone, self.at = phone, None
        self._stop = threading.Event()
        self._thread = threading.Thread(target=self._watch, daemon=True)

    def _look(self):
        log = read_log(self.phone.disk_log.read_bytes())
        if self.at is None and any(entry.flags & FLUSH for entry in log):
            self.at = time.time()

    def _watch(self):
        while self.at is None and not self._stop.wait(0.05):
            self._look()

    def __enter__(self):
        self.phone.switch_on()
        self._thread.start()
        return self

    def __exit__(self, *_):
        self._stop.set()
        self._thread.join()
        # The acknowledgement can come sooner after opening than the next look.
        self._look()


def damage_a_text(phone):
    """Leaves the phone off, with one of its texts damaged."""
    ready(phone)
    for text in (LOST, "three 555 666"):
        (part,) = phone.modem.deliver_sms(EARLIER, text)
        phone.record.wait("sms_acknowledged", 90, id=part)
    # Let the phone finish, as in the damage scenarios.
    time.sleep(5)
    phone.cut_power_losing_unflushed_writes()
    disk = phone.disk.read_bytes()
    phone.disk.write_bytes(flip_bit(disk, sector_of(disk, "message"), 1))


def then_shown_once(phone, case, mark):
    phone.first_picture()
    if case.disk == "damaged":
        phone.says("damage is reported", "Some information was damaged")
        phone.press("back")
    Person(phone, KEYPAD).open("messages")
    phone.says("the text is listed", TEXT, SENDER)
    Person(phone, KEYPAD).row(1)
    screen = phone.says("the text is shown", TEXT, SENDER)
    if words.available():
        times = sum(words.plain(TEXT) in words.plain(line.text) for line in words.read(screen))
        if times != 1:
            raise AssertionError(f"The text is shown {times} times")
