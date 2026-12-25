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
    numbers: tuple[str, ...]


def cases(dataset: Path) -> list[Threads]:
    entries = json.loads(dataset.read_text(encoding="utf-8"))
    return [Threads(e["name"], tuple(e["numbers"])) for e in entries]


def scenario(phone, case: Threads, references) -> None:
    """Given texts from numbers that differ only in their country
    When the person opens each conversation
    Then each holds its own text and nothing else.
    """
    ready(phone)
    person = Person(phone, KEYPAD)
    reader = given_reader(phone, person, references)
    texts = [str(111 * (at + 1)) * 3 for at in range(len(case.numbers))]
    for number, text in zip(case.numbers, texts):
        (part,) = phone.modem.deliver_sms(number, text)
        phone.record.wait("sms_acknowledged", 20, id=part)
    person.open("messages")
    phone.look(references, f"threads-{case.name.replace(' ', '-')}", [CLOCK, (340, 220, 140, 300)])
    shown = []
    for at in range(len(texts)):
        phone.press("down", "select")
        phone.show(f"conversation {at + 1}")
        shown.append(read_conversation(phone, person, reader))
        person.back()
    if sorted(shown) != sorted(texts):
        raise AssertionError(f"The conversations hold {shown}, expected {texts} apart")
