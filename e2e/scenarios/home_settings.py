"""UI-001: a quiet home screen that tells the truth, and settings that last."""

import json
from dataclasses import dataclass
from pathlib import Path

from person import CLOCK, HOME_CLOCK, WAYS, Person, ready

KINDS = ("home", "settings")


@dataclass(frozen=True)
class Look:
    name: str
    kind: str
    way: str
    signals: tuple[int, ...] = ()


def cases(dataset: Path) -> list[Look]:
    out = []
    for entry in json.loads(dataset.read_text(encoding="utf-8")):
        if entry["kind"] not in KINDS:
            raise ValueError(f"Unknown kind {entry['kind']!r}")
        signals = tuple(entry.get("signals", ()))
        out += [Look(f"{entry['kind']}-{way}", entry["kind"], way, signals) for way in WAYS]
    return out


def scenario(phone, case: Look, references) -> None:
    (home if case.kind == "home" else settings)(phone, case, references)


def home(phone, case, references):
    """Given a phone at home, ten seconds before a new minute
    When time passes, the signal changes, a call is missed and a message arrives
    Then the home screen shows each, and nothing else moves
    And the counts survive a power cut, and go once the person has looked.
    """
    phone.clock = "2026-03-04T05:06:30"
    ready(phone)
    person = Person(phone, case.way)
    phone.look(references, "home-clock-0506", timeout=5)
    phone.look(references, "home-clock-0507", timeout=60) if not references.approve \
        else (phone.changed_from(phone.glance(), timeout=60),
              phone.look(references, "home-clock-0507"))
    hidden = [CLOCK, HOME_CLOCK]
    for signal in case.signals:
        phone.modem.set_signal(signal)
        # The phone may only ask for the signal every ten seconds.
        phone.record.wait("command", 25, since=phone.record.mark(), text="AT+CSQ")
        phone.look(references, f"home-signal-{signal}", hidden)
    phone.modem.drop_network("searching")
    phone.look(references, "home-no-network", hidden)
    phone.modem.restore_network()
    phone.look(references, f"home-signal-{case.signals[-1]}", hidden)
    phone.modem.ring("+15550100")
    phone.record.wait("rang", 5)
    phone.settled()
    phone.modem.hang_up()
    phone.settled()
    person.end_call()
    phone.modem.deliver_sms("+15550199", "Hello")
    phone.record.wait("sms_acknowledged", 20)
    phone.look(references, "home-missed-and-unread", hidden)
    phone.cut_power_losing_unflushed_writes()
    ready(phone)
    phone.look(references, "home-missed-and-unread", hidden)
    person.open("phone")
    phone.show("missed call")
    person.back()
    person.open("messages")
    person.row(1)
    phone.show("message")
    person.back(2)
    phone.look(references, "home-after-looking", hidden)


def settings(phone, case, references):
    """Given a new phone
    When the person changes every setting
    Then each takes effect at once
    And all of them survive a power cut.
    """
    phone.clock = "2026-03-04T15:06:00"
    ready(phone)
    person = Person(phone, case.way)
    person.open("settings")
    phone.look(references, "settings-new", [CLOCK])
    # From the bottom up, because smaller text moves everything below it.
    person.row(3)
    phone.look(references, "settings-12-hour", [CLOCK])
    person_up(person, 1, 2)
    phone.look(references, "settings-dark", [CLOCK])
    person_up(person, 2, 0)
    phone.look(references, "settings-korean", [CLOCK])
    if person.by_touch:
        person.tap(240, 174 + 92)
    else:
        person.press("down", "select")
    phone.look(references, "settings-normal-text", [CLOCK])
    person.back()
    phone.look(references, "settings-home", [CLOCK, HOME_CLOCK])
    phone.cut_power_losing_unflushed_writes()
    ready(phone)
    if person.by_touch:
        person.tap(240, 682)
    else:
        person.press("down", "down", "down", "select")
    phone.look(references, "settings-kept", [CLOCK])


def person_up(person, steps, row):
    if person.by_touch:
        person.tap(240, 174 + 92 * row)
    else:
        person.press(*["up"] * steps, "select")
    person.phone.settled()
