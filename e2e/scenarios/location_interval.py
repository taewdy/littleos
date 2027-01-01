"""LOC-001: shared location goes out at its interval, whatever else the person does."""

import json
import time
from dataclasses import dataclass
from pathlib import Path

from person import KEYPAD, LIST, SHARING, Person, ready_to_send
from scenarios.hang import unlock

INTERVALS = (15, 30, 60, 120, 240, 480, 720, 1440)
USUAL = 60
# The position is read when a round is due, "one interval after" the last one (clock.md).
# The document gives no tolerance. These are far below the minute of the first change, so
# that a wait which that change starts again cannot pass.
EARLY, LATE = 2, 10
CHANGE_AFTER = 60
# Long enough to see a round that a change sets off by mistake.
NO_SECOND_ROUND = 60


@dataclass(frozen=True)
class Interval:
    name: str
    way: str
    minutes: int
    clock: str
    position: tuple
    contact: tuple[str, str]
    added_meanwhile: tuple[str, str]
    added_after: tuple[str, str]


def cases(dataset: Path) -> list[Interval]:
    data = json.loads(dataset.read_text(encoding="utf-8"))
    minutes = data.pop("interval_minutes")
    if minutes not in INTERVALS:
        raise ValueError("The phone offers no such interval")
    clock = data.pop("clock")
    rest = {key: tuple(value) for key, value in data.items()}
    # Takes longer than the interval, so once. The way of pressing does not matter here.
    return [Interval(f"every {minutes} min-{KEYPAD}", KEYPAD, minutes, clock, **rest)]


def scenario(phone, case: Interval, references) -> None:
    """Given location shared every 15 minutes
    When the person adds a contact a minute after the first round
    Then the next round goes out 15 minutes after the first, not earlier or later
    And only once, also when the person then adds another contact.
    """
    phone.clock = case.clock
    phone.modem.set_position(*case.position)
    ready_to_send(phone)
    person = Person(phone, case.way)
    person.new_contact(*case.contact)
    start_sharing(phone, person, case.minutes)
    first = phone.record.wait("position_read", 20)
    phone.record.wait("sms_sent", 20, number=case.contact[1])
    phone.says("sharing", "Sharing is on", f"Every {case.minutes} min", "Last sent")
    after_first = phone.record.mark()
    person.back(2)
    time.sleep(max(0, first.at + CHANGE_AFTER - 15 - time.time()))
    # Typing it takes a while, and keeps the display lit.
    person.new_contact(*case.added_meanwhile)
    phone.says("contact added", "Contacts", "Settings")
    phone.measurements["contact added after"] = time.time() - first.at

    left = first.at + case.minutes * 60 + LATE - time.time()
    while time.time() < first.at + case.minutes * 60 - EARLY - 1:
        phone.check()
        time.sleep(1)
    second = phone.record.wait("position_read", left, since=after_first)
    judge(phone, second.at - first.at, case.minutes)
    phone.record.wait("sms_sent", 20, since=after_first, number=case.contact[1])
    after_second = phone.record.mark()
    phone.press("select")
    unlock(phone, person)
    person.new_contact(*case.added_after)
    phone.record.never("position_read", NO_SECOND_ROUND, since=after_second)
    phone.show("later")
    texts = phone.record.find("sms_submitted")
    if [text.number for text in texts] != [case.contact[1]] * 2:
        raise AssertionError(f"Expected one text for each of two rounds, not {texts}")


def judge(phone, seconds, minutes):
    """Whether the second round came one interval after the first."""
    phone.measurements["second round after"] = seconds
    if not -EARLY <= seconds - minutes * 60 <= LATE:
        raise AssertionError(
            f"The second round came {seconds:.1f} s after the first, not {minutes} minutes"
        )


def start_sharing(phone, person, minutes=USUAL):
    """From the home screen, with the first contact."""
    person.open("settings")
    person.row(5)
    person.row(0, first=SHARING)
    person.row(0, first=LIST)
    person.left_label()
    presses = (INTERVALS.index(minutes) - INTERVALS.index(USUAL)) % len(INTERVALS)
    if person.by_touch:
        for _ in range(presses):
            person.tap(240, SHARING + 92)
            phone.settled()
        person.tap(240, 556)
    else:
        person.press("down", *["select"] * presses, "down", "select")
    phone.says("question", "Share your location?")
    person.confirm(y=314)
