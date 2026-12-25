"""TEL-001: answer, decline, make and end calls, and see how each one ended."""

import json
import time
from dataclasses import dataclass
from pathlib import Path

from person import CLOCK, DURATION, HOME_CLOCK, WAYS, Person, ready

OUTGOING = ("answer", "busy", "refuse", "ignore", "cancel as it rings", "end as they answer")
# "Calling", "Ringing" or "In call".
CALL_STATE = (20, 84, 440, 46)
# What the person is told about a call that nobody took.
UNANSWERED = {
    "busy": "They're on another call",
    "refuse": "Call declined",
    "ignore": "No answer",
}
INCOMING = ("answer and end", "answer and be left", "decline", "miss", "lose network")


@dataclass(frozen=True)
class Call:
    name: str
    way: str
    plan: str
    incoming: bool
    number: str | None


def cases(dataset: Path) -> list[Call]:
    data = json.loads(dataset.read_text(encoding="utf-8"))
    out = []
    for way in WAYS:
        for entry in data["incoming"]:
            if entry["plan"] not in INCOMING:
                raise ValueError(f"Unknown plan {entry['plan']!r}")
            out.append(Call(f"{entry['name']}-{way}", way, entry["plan"], True, entry["number"]))
        for plan in data["outgoing"]:
            if plan not in OUTGOING:
                raise ValueError(f"Unknown plan {plan!r}")
            out.append(Call(f"outgoing-{plan.replace(' ', '-')}-{way}", way, plan, False, data["number"]))
    if not out or len({case.name for case in out}) != len(out):
        raise ValueError("Expected calls with distinct names")
    return out


def scenario(phone, case: Call, references) -> None:
    """Given a phone at its home screen
    When someone calls, or the person calls someone
    Then the person sees each state and the network sees what the person chose
    And afterwards the phone is ready for the next call.
    """
    phone.modem.no_answer_after = 6.0
    ready(phone)
    person = Person(phone, case.way)
    (incoming if case.incoming else outgoing)(phone, person, case, references)
    # The line is free again.
    mark = phone.record.mark()
    phone.modem.ring("+15550199")
    phone.record.wait("rang", 5, since=mark, waiting=False)
    phone.modem.hang_up()


def incoming(phone, person, case, references):
    who = "hidden" if case.number is None else "number"
    # A hidden number is named in words, which the reference picture shows.
    caller = (case.number,) if case.number else ()
    phone.modem.ring(case.number)
    phone.look(references, f"call-incoming-{who}", ("Incoming call", *caller), [CLOCK])
    if case.plan == "miss":
        phone.modem.hang_up()
        # Nothing stays in the way. There is only a count, and the list of calls.
        phone.look(references, "home-1-missed", ("Contacts", "1 missed"), [CLOCK, HOME_CLOCK])
        person.open("phone")
        phone.says("missed call", *caller)
        person.back()
        if phone.record.find("answered_by_phone") or phone.record.find("rejected_by_phone"):
            raise AssertionError("The phone answered or declined by itself")
        return
    if case.plan == "decline":
        person.end_call()
        phone.record.wait("rejected_by_phone", 8, number=case.number or "")
        phone.look(references, f"call-declined-{who}", ("Call declined", *caller), [CLOCK])
        return
    person.answer()
    phone.record.wait("answered_by_phone", 8, number=case.number or "")
    phone.look(references, f"call-active-{who}", ("In call", "End call", *caller),
               [CLOCK, DURATION])  # fmt: skip
    if case.plan == "answer and end":
        person.end_call()
        phone.record.wait("ended_by_phone", 8, number=case.number or "")
    elif case.plan == "answer and be left":
        phone.modem.hang_up()
    else:
        phone.modem.drop_network("searching")
        phone.look(references, f"call-lost-{who}", ("The connection was lost", *caller),
                   [CLOCK, DURATION])  # fmt: skip
        phone.modem.restore_network()
        return
    phone.look(references, f"call-ended-{who}", ("Call ended", *caller), [CLOCK, DURATION])


def ended_at_once(phone, person, case):
    """Given a call that the person no longer wants
    When they end it in the very moment that the screen changes
    Then one press is enough, since it means the same before and after.
    """
    rings = case.plan == "cancel as it rings"
    # Ringing starts at once, but the phone has to find out.
    phone.modem.on_dial("ignore" if rings else "answer", after=5.0)
    person.dial(case.number)
    person.call()
    phone.record.wait("dial_attempt", 10)
    if not rings:
        phone.says("ringing", "Ringing", case.number)
    before = phone.glance().crop(CALL_STATE)
    deadline = time.monotonic() + 15
    while phone.glance().crop(CALL_STATE) == before:
        if time.monotonic() > deadline:
            raise AssertionError("The call never changed, so nothing was tested")
    mark = phone.record.mark()
    # Not person.end_call(), which waits as people do for a call that comes in.
    person.tap(240, 732) if person.by_touch else person.press("end")
    phone.show("ended at once")
    phone.record.wait("ended_by_phone", 4, since=mark, number=case.number)


def outgoing(phone, person, case, references):
    if case.plan in ("cancel as it rings", "end as they answer"):
        return ended_at_once(phone, person, case)
    phone.modem.on_dial(case.plan, after=3.0)
    person.dial(case.number)
    phone.look(references, f"dialler-{case.way}", (case.number,), [CLOCK])
    person.call()
    dialled = phone.record.wait("dial_attempt", 10)
    if dialled.number != case.number:
        raise AssertionError(f"Dialled {dialled.number!r}, not {case.number!r}")
    phone.look(references, "call-ringing", ("Ringing", case.number), [CLOCK])
    if case.plan == "answer":
        phone.record.wait("answered_by_network", 10)
        phone.look(references, "call-active-outgoing", ("In call", case.number),
                   [CLOCK, DURATION])  # fmt: skip
        person.end_call()
        phone.record.wait("ended_by_phone", 8, number=case.number or "")
        phone.look(references, "call-ended-outgoing", ("Call ended", case.number),
                   [CLOCK, DURATION])  # fmt: skip
    else:
        phone.record.wait("released", 15)
        phone.look(references, f"call-{case.plan}", (UNANSWERED[case.plan], case.number),
                   [CLOCK, DURATION])  # fmt: skip
