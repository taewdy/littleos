"""TEL-001: answer, decline, make and end calls, and see how each one ended."""

import json
from dataclasses import dataclass
from pathlib import Path

from person import CLOCK, DURATION, HOME_CLOCK, WAYS, Person, ready

OUTGOING = ("answer", "busy", "refuse", "ignore")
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
            out.append(Call(f"outgoing-{plan}-{way}", way, plan, False, data["number"]))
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
    phone.modem.ring(case.number)
    phone.look(references, f"call-incoming-{who}", [CLOCK])
    if case.plan == "miss":
        phone.modem.hang_up()
        phone.look(references, f"call-missed-{who}", [CLOCK])
        person.end_call()
        phone.look(references, "home-1-missed", [CLOCK, HOME_CLOCK])
        if phone.record.find("answered_by_phone") or phone.record.find("rejected_by_phone"):
            raise AssertionError("The phone answered or declined by itself")
        return
    if case.plan == "decline":
        person.end_call()
        phone.record.wait("rejected_by_phone", 8, number=case.number or "")
        phone.look(references, f"call-declined-{who}", [CLOCK])
        return
    person.answer()
    phone.record.wait("answered_by_phone", 8, number=case.number or "")
    phone.look(references, f"call-active-{who}", [CLOCK, DURATION])
    if case.plan == "answer and end":
        person.end_call()
        phone.record.wait("ended_by_phone", 8, number=case.number or "")
    elif case.plan == "answer and be left":
        phone.modem.hang_up()
    else:
        phone.modem.drop_network("searching")
        phone.look(references, f"call-lost-{who}", [CLOCK, DURATION])
        phone.modem.restore_network()
        return
    phone.look(references, f"call-ended-{who}", [CLOCK, DURATION])


def outgoing(phone, person, case, references):
    phone.modem.on_dial(case.plan, after=3.0)
    person.dial(case.number)
    phone.look(references, f"dialler-{case.way}", [CLOCK])
    person.call()
    dialled = phone.record.wait("dial_attempt", 10)
    if dialled.number != case.number:
        raise AssertionError(f"Dialled {dialled.number!r}, not {case.number!r}")
    phone.look(references, "call-ringing", [CLOCK])
    if case.plan == "answer":
        phone.record.wait("answered_by_network", 10)
        phone.look(references, "call-active-outgoing", [CLOCK, DURATION])
        person.end_call()
        phone.record.wait("ended_by_phone", 8, number=case.number or "")
        phone.look(references, "call-ended-outgoing", [CLOCK, DURATION])
    else:
        phone.record.wait("released", 15)
        phone.look(references, f"call-{case.plan}", [CLOCK, DURATION])
