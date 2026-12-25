"""MSG-001: people whose numbers only look alike are never mixed up."""

import json
from dataclasses import dataclass
from pathlib import Path

from person import CLOCK, KEYPAD, Person, ready
from reading import read_conversation
from scenarios.incoming_sms import given_reader


@dataclass(frozen=True)
class Threads:
    name: str
    conversations: tuple[tuple[str, ...], ...]
    imsi: str = ""


def cases(dataset: Path) -> list[Threads]:
    entries = json.loads(dataset.read_text(encoding="utf-8"))
    return [
        Threads(e["name"], tuple(map(tuple, e["conversations"])), e.get("imsi", ""))
        for e in entries
    ]


def scenario(phone, case: Threads, references) -> None:
    """Given texts from numbers that differ only in their country
    When the person opens each conversation
    Then each holds its own texts and nothing else
    And two forms of one number at home are the same person.
    """
    if case.imsi:
        phone.modem.imsi = case.imsi
    ready(phone)
    person = Person(phone, KEYPAD)
    reader = given_reader(phone, person, references)
    texts, digit = [], 0
    for numbers in case.conversations:
        texts.append("")
        for number in numbers:
            digit += 1
            (part,) = phone.modem.deliver_sms(number, str(digit) * 9)
            phone.record.wait("sms_acknowledged", 20, id=part)
            texts[-1] += str(digit) * 9
    person.open("messages")
    phone.look(references, f"threads-{case.name.replace(' ', '-')}",
               ("New message", *(text[-9:] for text in texts)), [CLOCK, (340, 220, 140, 300)])  # fmt: skip
    shown = []
    for at in range(len(texts)):
        phone.press("down", "select")
        phone.show(f"conversation {at + 1}")
        shown.append(read_conversation(phone, person, reader))
        person.back()
    if sorted(shown) != sorted(texts):
        raise AssertionError(f"The conversations hold {shown}, expected {texts} apart")
