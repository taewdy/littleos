"""LOC-001: location goes only to chosen people, only while it is on."""

import json
from dataclasses import dataclass
from pathlib import Path

from person import CLOCK, SHARING, WAYS, Person, home_picture, ready

LAST_SENT = (132, 308, 348, 32)
# The words before the time.
LAST_LINE = (24, 300, 106, 40)


@dataclass(frozen=True)
class Sharing:
    name: str
    way: str
    refused: bool
    contacts: tuple[tuple[str, str], ...]
    chosen: int
    latitude: float
    longitude: float
    clock: str
    an_hour_later: str


def cases(dataset: Path) -> list[Sharing]:
    data = json.loads(dataset.read_text(encoding="utf-8"))
    plans = data.pop("plans")
    data["contacts"] = tuple(tuple(contact) for contact in data["contacts"])
    return [
        Sharing(f"{plan}-{way}", way, refused=plan == "refused", **data)
        for plan in plans
        for way in WAYS
    ]


def scenario(phone, case: Sharing, references) -> None:
    """Given two contacts and a known position
    When the person chooses one of them and starts sharing
    Then that contact alone gets the position at once
    And every screen says that location is being shared
    And it goes on after a power cut, on schedule
    And after stopping, nothing more is read or sent, even after a power cut.
    """
    phone.clock = case.clock
    phone.modem.set_position(case.latitude, case.longitude, 12, 1772600760)
    ready(phone)
    person = Person(phone, case.way)
    for name, number in case.contacts:
        person.new_contact(name, number)
    if phone.record.find("position_read"):
        raise AssertionError("The position was read before anyone agreed to share it")
    if case.refused:
        phone.modem.on_send("reject")
    start(phone, person, case, references)
    if case.refused:
        phone.record.wait("sms_submitted", 15)
        phone.settled(still_for=6, ignore=[CLOCK], timeout=20)
        refused = phone.look(references, "location-refused", [CLOCK, LAST_SENT])
        # Once a text really goes, the line about the last one has to change,
        # or it was already claiming that the refused text had been sent.
        phone.modem.on_send(report="delivered")
        mark = phone.record.mark()
        send_now(phone, person)
        phone.record.wait("sms_sent", 15, since=mark)
        phone.settled(still_for=6, ignore=[CLOCK], timeout=20)
        sent = phone.show("sent after all")
        if refused.crop(LAST_LINE) == sent.crop(LAST_LINE):
            raise AssertionError(
                "The network refused the location, but the screen looks as if it was sent"
            )
        return
    number = case.contacts[case.chosen][1]
    message = given_position_sent(phone, number, case, 0)
    phone.look(references, "location-on", [CLOCK, LAST_SENT], 15)
    person.back(2)
    home_picture(phone, references, "location-home")
    person.open("messages")
    phone.look(references, "location-messages", [CLOCK, (340, 226, 140, 44)])
    person.back()

    phone.cut_power_losing_unflushed_writes()
    phone.record.never("sms_submitted", 0, since=message)
    phone.clock = case.an_hour_later
    ready(phone)
    message = given_position_sent(phone, number, case, message, 60)
    home_picture(phone, references, "location-home")

    person.open("settings")
    person.row(5)
    stop(phone, person)
    # Stopping may wait for a call in progress. It must not be claimed early.
    phone.look(references, "location-off", [CLOCK], 20)
    mark = phone.record.mark()
    phone.cut_power_losing_unflushed_writes()
    phone.clock = case.clock.replace("T05", "T09")
    ready(phone)
    home_picture(phone, references, "location-home-off")
    phone.record.never("position_read", 5, since=mark)
    phone.record.never("sms_submitted", 0, since=mark)


def start(phone, person, case, references):
    person.open("settings")
    person.row(5)
    phone.look(references, "location-off-new", [CLOCK])
    person.row(0, first=SHARING)
    person.row(case.chosen)
    phone.look(references, "location-chosen", [CLOCK])
    person.left_label()
    if person.by_touch:
        person.tap(240, 556)
    else:
        person.press("down", "down", "select")
    phone.look(references, "location-question", [CLOCK])
    phone.record.never("position_read", 1)
    person.confirm(y=314)


def send_now(phone, person):
    """The button has the focus after starting."""
    person.tap(240, 580) if person.by_touch else person.press("select")


def stop(phone, person):
    if person.by_touch:
        person.tap(240, 664)
    else:
        person.press("down", "down", "down", "select")


def given_position_sent(phone, number, case, since, timeout=20):
    """Wait for one text with the position, and return a mark after it."""
    sent = phone.record.wait("sms_sent", timeout, since=since)
    wanted = f"{case.latitude:.6f}", f"{case.longitude:.6f}"
    if sent.number != number or not all(part in sent.text for part in wanted):
        raise AssertionError(f"Expected {wanted} to {number}, not {sent}")
    phone.record.never("sms_sent", 2, since=phone.record.mark())
    if len(phone.record.find("sms_sent", since=since)) != 1:
        raise AssertionError("The position was sent more than once")
    return phone.record.mark()
