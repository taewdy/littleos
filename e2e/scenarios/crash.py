"""REL-001: one service crashing never takes the phone away.

Only for the separate crash-test image, where a digit on the serial line crashes
a service. The shipped image has no such input.
"""

import json
import time
from dataclasses import dataclass
from pathlib import Path

from person import CLOCK, KEYPAD, TOUCH, Person, home_picture, ready

SERVICES = {"data": b"1", "phone": b"2", "location": b"3", "ui": b"4"}
MOMENTS = ("idle", "in a call", "sending", "sharing")
PAT = "15550100"
SMS = "+15550199"


@dataclass(frozen=True)
class Crash:
    name: str
    service: str
    moment: str
    way: str


def cases(dataset: Path) -> list[Crash]:
    data = json.loads(dataset.read_text(encoding="utf-8"))
    if not set(data["services"]) <= SERVICES.keys() or not set(data["moments"]) <= set(MOMENTS):
        raise ValueError("Unknown service or moment")
    out = []
    for moment in data["moments"]:
        for service in data["services"]:
            # Alternate, so that each service is followed by both ways of use.
            way = (KEYPAD, TOUCH)[len(out) % 2 ^ len(out) // len(data["services"]) % 2]
            name = f"{service}-{moment.replace(' ', '-')}-{way}"
            out.append(Crash(name, service, moment, way))
    return out


def scenario(phone, case: Crash, references) -> None:
    """Given a phone with a contact and a message, idle or busy with something
    When one service crashes
    Then exactly one fault is taken, by a service and not by the kernel
    And within ten seconds the phone works again, with a live call still up
    And what was stored is still there, also after the power is cut
    And a message being sent is never sent twice.
    """
    phone.allowed_service_faults = 1
    phone.modem.set_position(-33.8568, 151.2153, 12, 1772600760)
    ready(phone)
    person = Person(phone, case.way)
    person.new_contact("Pat", PAT)
    phone.modem.deliver_sms(SMS, "Hello")
    phone.record.wait("sms_acknowledged", 20)
    sharing = case.moment == "sharing"
    before = given_moment(phone, person, case)

    phone.type_on_serial(SERVICES[case.service])
    deadline = time.monotonic() + 5
    while phone.service_faults < 1:
        phone.check()
        if time.monotonic() > deadline:
            raise AssertionError("The service did not crash, so nothing was tested")
        time.sleep(0.05)
    time.sleep(3)
    phone.show("after the crash")

    then_moment_recovers(phone, person, case, before)
    home = "crash-home-sharing" if sharing else "crash-home"
    says = ("1 unread", *["Sharing location"] * sharing)
    home_picture(phone, references, home, *says, timeout=20)
    then_phone_works(phone, person)
    phone.cut_power_losing_unflushed_writes()
    phone.allowed_service_faults = 0
    ready(phone)
    home_picture(phone, references, f"{home}-later", "2 unread", *says[1:], timeout=20)
    person.open("contacts")
    phone.look(references, f"crash-contacts{'-sharing' * sharing}",
               ("New contact", "Pat", PAT), [CLOCK])  # fmt: skip


def given_moment(phone, person, case):
    """Leaves a mark in the record from just before the crash."""
    if case.moment == "in a call":
        phone.modem.ring(SMS)
        phone.settled()
        time.sleep(0.5)
        person.answer()
        phone.record.wait("answered_by_phone", 10)
        phone.show("in a call")
    elif case.moment == "sending":
        # The network has the message but its answer is on the way.
        phone.modem.on_send("ignore")
        person.open("messages")
        person.row(0)
        person.row(1)
        person.strokes("44")
        person.send()
        phone.record.wait("sms_submitted", 15)
        phone.show("sending")
    elif case.moment == "sharing":
        person.open("settings")
        person.row(5)
        person.row(0, first=366)
        person.row(0)
        person.left_label()
        if person.by_touch:
            person.tap(240, 556)
        else:
            person.press("down", "down", "select")
        phone.settled()
        person.confirm(y=314)
        phone.record.wait("sms_sent", 20)
        phone.show("sharing")
        person.back(2)
    return phone.record.mark()


def then_moment_recovers(phone, person, case, mark):
    if case.moment == "in a call":
        if phone.record.find("ended_by_phone", since=mark) or phone.modem.call is None:
            raise AssertionError("The crash ended the call")
        # The red key is the lowest button of every call screen.
        person.end_call()
        phone.record.wait("ended_by_phone", 15, since=mark)
        time.sleep(6)
        phone.settled()
    elif case.moment == "sending":
        # The interface keeps its place unless it was the one that crashed.
        phone.modem.on_send(report="delivered")
        phone.record.never("sms_submitted", 8, since=mark)
        if case.service != "ui":
            person.back(3)
    elif case.moment == "sharing":
        phone.record.never("sms_submitted", 5, since=mark)


def then_phone_works(phone, person):
    """From home: a call out, a message in, a call in."""
    mark = phone.record.mark()
    phone.modem.on_dial("busy", after=0.5)
    person.dial(PAT)
    person.call()
    dialled = phone.record.wait("dial_attempt", 15, since=mark)
    if dialled.number != PAT:
        raise AssertionError(f"Dialled {dialled.number!r}, not {PAT!r}")
    phone.record.wait("released", 10, since=mark)
    phone.settled()
    person.end_call()
    phone.settled()
    person.back(2 if person.by_touch else 1)
    phone.modem.deliver_sms(SMS, "Hello again")
    phone.record.wait("sms_acknowledged", 30, since=mark)
    phone.modem.ring(SMS)
    phone.settled()
    time.sleep(0.6)
    person.end_call()
    phone.record.wait("rejected_by_phone", 10, since=mark)
