"""LOC-001: no location leaves the phone after the person has been told it stopped."""

import json
import time
from dataclasses import dataclass
from pathlib import Path

from person import CLOCK, PERSON, SHARING, WAYS, Person, ready

ACTIONS = ("stop sharing", "edit number", "delete contact")
# Where every screen says that location is being shared.
INDICATOR = (160, 2, 224, 40)


@dataclass(frozen=True)
class Revoking:
    name: str
    way: str
    action: str
    contacts: tuple[tuple[str, str], ...]


def cases(dataset: Path) -> list[Revoking]:
    data = json.loads(dataset.read_text(encoding="utf-8"))
    contacts = tuple(tuple(contact) for contact in data["contacts"])
    if len(contacts) < 2 or not set(data["actions"]) <= set(ACTIONS):
        raise ValueError("Expected known actions and at least two contacts")
    return [
        Revoking(f"{action}-{way}", way, action, contacts)
        for action in data["actions"]
        for way in WAYS
    ]


def scenario(phone, case: Revoking, references) -> None:
    """Given location shared with several people, and a slow network
    When the first text is on its way and the others are waiting
    And the person stops sharing, or changes or deletes the last contact
    Then once the phone confirms, no location is handed over for sending
    any more: to nobody, or not to the number that is no longer meant.
    """
    phone.modem.set_position(-33.8568, 151.2153, 12, 1772600760)
    ready(phone)
    person = Person(phone, case.way)
    for name, number in case.contacts:
        person.new_contact(name, number)
    # Long enough to act before the second text is handed over.
    phone.modem.result_delay = 25.0
    start_with_all(phone, person, case.contacts)
    first = phone.record.wait("sms_submitted", 20)
    last = case.contacts[-1][1]
    if first.number == last:
        raise AssertionError("The texts go out in an unexpected order")
    if case.action == "stop sharing":
        # At once, while the notice about sharing is still on the screen.
        phone.settled()
        person.stop_sharing()
        wait_until_not_shared(phone)
        recipients = [number for _, number in case.contacts]
        said = ("Sharing is off",), ("Sharing location", "Stop sharing")
    else:
        change_last(phone, person, case)
        recipients = [last]
        edited = case.action == "edit number"
        said = (("Share with", "again?") if edited else ("New contact",)), ()
    confirmed = phone.record.mark()
    phone.measurements["confirmed after first text"] = time.time() - first.at
    phone.says("confirmed", *said[0], never=said[1])
    if len(phone.record.find("sms_submitted")) > 1:
        raise AssertionError("Too slow: other texts had already gone, nothing was tested")
    time.sleep(25.0 * len(case.contacts) + 10)
    late = [
        event.number
        for event in phone.record.find("sms_submitted", since=confirmed)
        if event.number in recipients
    ]
    phone.show("later")
    if late:
        raise AssertionError(f"Location went to {late} after the phone had confirmed")


def start_with_all(phone, person, contacts):
    person.open("settings")
    person.row(5)
    person.row(0, first=SHARING)
    for at in range(len(contacts)):
        if person.by_touch:
            person.tap(240, 174 + 92 * at)
        else:
            person.press(*["down"] * (at > 0), "select")
    phone.says("everyone chosen", *(name for name, _ in contacts))
    person.left_label()
    if person.by_touch:
        person.tap(240, 556)
    else:
        person.press("down", "down", "select")
    phone.says("question", "Share your location?", *(name for name, _ in contacts))
    # The question names everyone, so its buttons may be one line lower.
    if person.by_touch:
        person.tap(240, 330)
    else:
        person.press("up", "select")


def wait_until_not_shared(phone, timeout=30):
    deadline = time.monotonic() + timeout
    while not phone.glance().crop(INDICATOR).blank():
        phone.check()
        if time.monotonic() > deadline:
            raise AssertionError(f"Sharing still shows as on after {timeout} s")
        time.sleep(0.1)


def change_last(phone, person, case):
    """From the location screen to the last contact, which is changed for good."""
    person.back(2)
    person.open("contacts")
    person.row(len(case.contacts))
    before = phone.settled()
    if case.action == "edit number":
        person.row(2, first=PERSON)
        person.next_field()
        person.strokes("9")
        before = phone.settled()
        person.save()
        before = phone.changed_from(before, [CLOCK, (0, 124, 480, 676)], timeout=12)
        phone.says("new number question", "Save the new number?", f"with {case.contacts[-1][0]} stops")
        person.confirm(y=396)
    else:
        person.row(3, first=PERSON)
        before = phone.settled()
        person.confirm()
    phone.changed_from(before, [CLOCK, (0, 124, 480, 676)], timeout=12)
