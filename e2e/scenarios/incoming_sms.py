"""MSG-001, REL-001: a received message is complete, and acknowledged only once safe."""

import json
import re
from dataclasses import dataclass, replace
from pathlib import Path

import words
from person import CLOCK, HOME_CLOCK, KEYPAD, TOUCH, Person, ready
from reading import NO_REPLY, Reader, read_conversation

# Where the time is, below a message that ends near the bottom.
TIMES = (0, 226, 130, 420)
CALIBRATION = "+15550177", (
    "0123456789 1357924680 0246813579 9876543210 "
    "5061728394 1122334455 6677889900 8031469752"
)


@dataclass(frozen=True)
class Incoming:
    name: str
    sender: str
    text: str
    named: bool = False
    parts: tuple[int, ...] | None = None
    # Lose power as soon as this many parts are acknowledged. None keeps it on.
    power_loss_after: int | None = None
    way: str = KEYPAD


def cases(dataset: Path) -> list[Incoming]:
    """Each message as listed, then again with a power cut between any two parts.

    `{n}` in a text is replaced by a different number at each repetition, so that
    any piece that is lost or doubled shows.
    """
    import qemu  # noqa: F401  Adds the simulator to the import path.
    from gsm import segment

    out = []
    for entry in json.loads(dataset.read_text(encoding="utf-8")):
        text, repeat = entry.pop("text"), entry.pop("repeat", 1)
        text = "".join(text.replace("{n}", f"{n:03d}") for n in range(1, repeat + 1))
        parts = entry.pop("parts", None)
        message = Incoming(text=text, parts=tuple(parts) if parts else None, **entry)
        count = len(segment(text))
        out.append(replace(message, name=f"{message.name}, by keypad"))
        out.append(replace(message, name=f"{message.name}, by touch", way=TOUCH))
        for cut in range(1, len(parts or range(count))):
            name = f"{message.name}, power lost after {cut}"
            way = TOUCH if cut % 2 else KEYPAD
            out.append(replace(message, name=name, power_loss_after=cut, way=way))
    if not out or len({case.name for case in out}) != len(out):
        raise ValueError("Expected messages with distinct names")
    return out


def scenario(phone, case: Incoming, references) -> None:
    """Given a phone that is ready for messages
    When the network delivers the message, and power may be lost between parts
    Then every part is acknowledged exactly once
    And the message is listed under the named sender or number
    And opening it and scrolling through shows every digit of the text, in order and once
    But after a power cut one incomplete message, marked with …, may remain beside it
    And a named sender offers no reply.
    """
    ready(phone)
    person = Person(phone, case.way)
    reader = given_reader(phone, person, references)
    phone.look(references, "home-nothing-new", ("Contacts", "Settings"),
               [CLOCK, HOME_CLOCK], never=("unread", "missed"))  # fmt: skip
    mark = phone.record.mark()
    ids = phone.modem.deliver_sms(
        case.sender,
        case.text,
        parts=list(case.parts) if case.parts else None,
        named=case.named,
    )
    if case.power_loss_after:
        acknowledged = ids[case.power_loss_after - 1]
        phone.record.wait("sms_acknowledged", 30, id=acknowledged)
        # Only flushed writes survive, so an early acknowledgement loses text.
        phone.cut_power_losing_unflushed_writes()
        ready(phone)
    for part in ids:
        phone.record.wait("sms_acknowledged", 30, id=part)
    done = [event.id for event in phone.record.find("sms_acknowledged", since=mark)]
    if done != ids:
        raise AssertionError(f"Acknowledged parts {done}, expected {ids}")
    person.open("messages")
    phone.show("listed")
    person.row(1)
    phone.show("opened")
    if case.named and case.power_loss_after is None:
        slug = re.sub("[^A-Za-z0-9]+", "-", case.name.split(",")[0])
        phone.look(references, f"incoming-{slug}-{case.way}",
                   (case.sender, "you can't reply"), [CLOCK, TIMES])  # fmt: skip
    if case.named:
        reader.window = NO_REPLY
    pages = []
    shown = read_conversation(phone, person, reader, pages=pages)
    whole, *after_a_cut = acceptable(case)
    if shown != whole:
        if shown not in after_a_cut:
            wanted = " or ".join([whole, *after_a_cut])
            raise AssertionError(f"The conversation shows {shown!r}, expected {wanted}")
        phone.measurements["text split or one part repeated by the cut"] = "yes"
        if not marked_incomplete(phone, pages):
            raise AssertionError("A message lacks parts, but no … says so")
    if case.named:
        mark = phone.record.mark()
        # Neither the green key nor where the send button would be does anything.
        phone.press("2", "call", "select")
        phone.touch(428, 688)
        phone.record.never("dial_attempt", 1, since=mark)
        phone.record.never("sms_submitted", 0, since=mark)


def acceptable(case) -> list[str]:
    """The digits a conversation may show. The whole text once, in order, comes first.

    Only a power cut in the middle allows more (ruling in README.md, known limits). The
    phone may then keep two messages, from before and from after the cut. Each is in
    order, together they have every part, and the incomplete first one may share one
    part with the second. So neither the whole text twice nor a part repeated within
    one message is ever acceptable.
    """
    from gsm import segment

    pieces = segment(case.text)
    every = set(range(1, len(pieces) + 1))
    orders = [sorted(every)]
    if cut := case.power_loss_after:
        arrivals = list(case.parts or orders[0])
        # The part after the last acknowledged one may have been stored as well.
        for first in (set(arrivals[:cut]), set(arrivals[: cut + 1])):
            for second in (set(arrivals[cut:]), every - first):
                if first != every and first | second == every and len(first & second) <= 1:
                    orders.append(sorted(first) + sorted(second))
    texts = ("".join(pieces[at - 1] for at in order) for order in orders)
    return list(dict.fromkeys("".join(re.findall("[0-9]", text)) for text in texts))


def marked_incomplete(phone, pages) -> bool:
    """Whether a … stands for missing parts anywhere in the conversation."""
    if not words.available():
        phone.words_unchecked += 1
        return True
    return any(
        "…" in line.text or "..." in line.text for page in pages for line in words.read(page)
    )


def given_reader(phone, person, references):
    """Learn how digits look from a message whose picture a person has approved."""
    # By keypad for both, since on-screen keys would leave too little room.
    # Preparing the tester is not part of what the person has to manage.
    setter, (number, text) = Person(phone, KEYPAD), CALIBRATION
    phone.modem.deliver_sms(number, text)
    phone.record.wait("sms_acknowledged", 30)
    setter.open("messages")
    setter.row(1)
    time_line = (0, 340, 240, 40)
    screen = phone.look(references, "calibration", (number, *text.split()), [CLOCK, time_line])
    reader = Reader(person.way)
    reader.learn(screen, text.replace(" ", ""))
    setter.back(2)
    return reader
