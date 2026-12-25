"""MSG-001: write and send, see what became of it, and try again after a failure."""

import json
from dataclasses import dataclass
from pathlib import Path

from person import CLOCK, WAYS, Person, ready

# Times beside bubbles are to the left of the state, which stays visible.
FATES = ("delivered", "sent", "refused then retried", "not delivered", "no network")


# The same for a text that the network refused and one that it could not deliver.
FAILED = "Not delivered. Select to try again."
# What the conversation says, and what would be untrue.
STATES = {
    "failed": (FAILED, ("Not sent", "Sending")),
    "not-delivered": (FAILED, ("Not sent", "Sending")),
    "sent": ("Sent", ("Not sent", "Delivered", "Sending")),
    # "Not delivered" has the word in it, but must not pass for it.
    "delivered": ("Delivered", ("Not delivered", "Not sent", "Sending")),
}


@dataclass(frozen=True)
class Outgoing:
    name: str
    way: str
    fate: str
    text: str
    strokes: str
    # Presses of the bottom left label, which cycles through the kinds of writing.
    writing: int = 0
    parts: int = 1


def cases(dataset: Path) -> list[Outgoing]:
    out = []
    for entry in json.loads(dataset.read_text(encoding="utf-8")):
        repeat = entry.pop("repeat", 1)
        for key in ("text", "strokes"):
            entry[key] = entry[key] * repeat
        # A new message starts with a capital.
        entry["text"] = entry["text"][:1].upper() + entry["text"][1:]
        if entry["fate"] not in FATES:
            raise ValueError(f"Unknown fate {entry['fate']!r}")
        name = entry.pop("name")
        out += [Outgoing(f"{name}-{way}", way, **entry) for way in WAYS]
    return out


def scenario(phone, case: Outgoing, references) -> None:
    """Given a contact
    When the person writes to them and sends it
    Then exactly that text reaches the network once
    And the conversation says what became of it
    And a message that failed can be sent again without writing it again.
    """
    ready(phone)
    person = Person(phone, case.way)
    person.new_contact("Pat", "15550100")
    given_fate(phone, case.fate)
    person.open("messages")
    person.row(0)
    person.row(1)
    for _ in range(case.writing):
        person.left_label()
    person.strokes(case.strokes)
    phone.show("written")
    person.send()
    slug = case.name.removesuffix(f"-{case.way}")
    # With keys on the screen there is less room, so touch has its own pictures.
    def look(state):
        name = f"sms-{slug}-{state}-{case.way}"
        says, never = STATES[state]
        # Of a long text only the end may be on the screen.
        short = (case.text,) if len(case.text) < 20 else ()
        phone.look(references, name, (says, "Pat", *short), [CLOCK, *times(state)], 75, never)

    if case.fate in ("refused then retried", "no network"):
        look("failed")
        if phone.record.find("sms_sent"):
            raise AssertionError("The network took a message it should have refused")
        phone.modem.restore_network()
        phone.modem.on_send(report="delivered")
        if person.by_touch:
            person.tap(440, 204)
        else:
            person.press("up", "select")
        sent_once(phone, case)
        look("delivered")
        return
    sent_once(phone, case)
    if case.fate == "sent":
        look("sent")
        phone.modem.release_reports()
        look("delivered")
    else:
        look(case.fate.replace(" ", "-"))


def times(state):
    """The time is to the left of the state, below a bubble of one line.

    A failure has no time, and all of its words count.
    """
    if state in ("failed", "not-delivered"):
        return []
    return [(0, 238, 396 if state == "sent" else 326, 32)]


def given_fate(phone, fate):
    if fate == "no network":
        phone.modem.drop_network("searching")
    elif fate == "refused then retried":
        phone.modem.on_send("reject")
    elif fate == "not delivered":
        phone.modem.on_send(report="failed")
    else:
        phone.modem.on_send(report="hold" if fate == "sent" else "delivered")


def sent_once(phone, case):
    sent = phone.record.wait("sms_sent", 60)
    if (sent.number, sent.text, sent.parts) != ("15550100", case.text, case.parts):
        raise AssertionError(f"Sent {sent}, expected {case.text!r} in {case.parts}")
    phone.record.never("sms_sent", 1, since=phone.record.mark())
    if len(phone.record.find("sms_sent")) != 1:
        raise AssertionError("The message was sent more than once")
