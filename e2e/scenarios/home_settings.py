"""UI-001: a quiet home screen that tells the truth, and settings that last."""

import json
from dataclasses import dataclass
from pathlib import Path

from person import CLOCK, HOME_CLOCK, WAYS, Person, ready

KINDS = ("home", "settings")
# Bars, or what replaces them without a network.
SIGNAL = (0, 0, 200, 44)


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
    quiet = ("Contacts", "Settings")
    # The whole screen, so that nothing but the time may move.
    phone.look(references, "home-clock-0506", (*quiet, "05:06"), timeout=5)
    phone.look(references, "home-clock-0507", (*quiet, "05:07"), timeout=60)
    hidden = [CLOCK, HOME_CLOCK]
    bars = []
    for signal in case.signals:
        phone.modem.set_signal(signal)
        # The phone may only ask for the signal every ten seconds.
        phone.record.wait("command", 25, since=phone.record.mark(), text="AT+CSQ")
        screen = phone.look(references, f"home-signal-{signal}", quiet, hidden, change=True)
        bars.append(screen.crop(SIGNAL))
    phone.modem.drop_network("searching")
    bars.append(phone.look(references, "home-no-network", quiet, hidden, 25, change=True)
                .crop(SIGNAL))  # fmt: skip
    if len(set(bars)) != len(bars):
        raise AssertionError("Different signals look the same")
    phone.modem.restore_network()
    phone.look(references, f"home-signal-{case.signals[-1]}", quiet, hidden, 25)
    phone.modem.ring("+15550100")
    phone.record.wait("rang", 5)
    phone.settled()
    phone.modem.hang_up()
    # A call that nobody took leaves only its count.
    phone.says("missed", "Contacts", "1 missed")
    phone.modem.deliver_sms("+15550199", "Hello")
    phone.record.wait("sms_acknowledged", 20)
    phone.look(references, "home-missed-and-unread",
               (*quiet, "1 missed", "1 unread"), hidden)  # fmt: skip
    phone.cut_power_losing_unflushed_writes()
    ready(phone)
    phone.look(references, "home-missed-and-unread",
               (*quiet, "1 missed", "1 unread"), hidden)  # fmt: skip
    person.open("phone")
    phone.says("missed call", "+15550100")
    person.back()
    person.open("messages")
    person.row(1)
    phone.says("message", "Hello", "+15550199")
    person.back(2)
    phone.look(references, "home-after-looking", quiet, hidden, never=("unread", "missed"))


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
    phone.look(references, "settings-new",
               ("Language", "English", "Large", "Light", "15:06"), [CLOCK])  # fmt: skip
    # From the bottom up, because smaller text moves everything below it.
    person.row(3)
    phone.look(references, "settings-12-hour", ("Language", "3:06"), [CLOCK],
               never=("15:06",))  # fmt: skip
    person.top()
    person.appearance("dark")
    person.back()
    screen = phone.look(references, "settings-dark", ("Language", "Dark"), [CLOCK])
    if not screen.dark():
        raise AssertionError("The dark appearance is light")
    person.top()
    person.row(0)
    phone.look(references, "settings-korean", ("언어", "한국어", "크게"), [CLOCK],
               never=("Language",))  # fmt: skip
    person.top()
    person.row(1)
    phone.look(references, "settings-normal-text", ("언어", "보통"), [CLOCK],
               never=("크게",))  # fmt: skip
    person.back()
    phone.look(references, "settings-home", ("연락처", "설정"), [CLOCK, HOME_CLOCK])
    phone.cut_power_losing_unflushed_writes()
    ready(phone)
    if person.by_touch:
        person.tap(240, 682)
    else:
        person.press("down", "down", "down", "select")
    screen = phone.look(references, "settings-kept", ("언어", "한국어", "보통", "어둡게"),
                        [CLOCK], never=("15:0",))  # fmt: skip
    if not screen.dark():
        raise AssertionError("The appearance was not kept")
