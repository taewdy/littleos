"""CON-001: create, use, edit and delete a contact, each surviving a power cut."""

import json
from dataclasses import dataclass
from pathlib import Path

from person import CLOCK, PERSON, WAYS, Person, ready, taps


@dataclass(frozen=True)
class Contact:
    name: str
    way: str
    person: str
    number: str
    added_letters: str
    added_digits: str


def cases(dataset: Path) -> list[Contact]:
    entries = json.loads(dataset.read_text(encoding="utf-8"))
    return [
        Contact(f"{entry['person']}-{way}", way, **entry)
        for entry in entries
        for way in WAYS
    ]


def scenario(phone, case: Contact, references) -> None:
    """Given a phone without contacts
    When the person creates a contact, then edits it, then deletes it
    And the power is cut after each, losing every write not yet flushed
    Then the list shows exactly the last change
    And calling the contact dials the number it was given.
    """
    ready(phone)
    person = Person(phone, case.way)
    person.new_contact(case.person, case.number)
    after_a_power_cut(phone, person, references, f"contact-created-{case.person}",
                      case.person, case.number)  # fmt: skip
    call_first(phone, person, case.number)

    person.open("contacts")
    person.row(1)
    person.row(2, first=PERSON)
    person.strokes(taps(case.added_letters))
    person.next_field()
    person.strokes(case.added_digits)
    person.save()
    name, number = case.person + case.added_letters, case.number + case.added_digits
    phone.look(references, f"contact-saved-{case.person}", (name, number), [CLOCK],
               never=("Edit contact",))  # fmt: skip
    after_a_power_cut(phone, person, references, f"contact-edited-{case.person}", name, number)
    call_first(phone, person, number)

    person.open("contacts")
    person.row(1)
    person.row(3, first=PERSON)
    phone.look(references, f"contact-delete-question-{case.person}",
               ("Delete", name, "?", "This can't be undone"), [CLOCK])  # fmt: skip
    person.confirm()
    phone.look(references, "contact-deleted", ("No contacts yet",), [CLOCK], never=(name,))
    after_a_power_cut(phone, person, references, "contacts-empty", "No contacts yet")


def after_a_power_cut(phone, person, references, name, *says):
    """Leaves the phone at home."""
    phone.cut_power_losing_unflushed_writes()
    ready(phone)
    person.open("contacts")
    phone.look(references, name, ("New contact", *says), [CLOCK])
    person.back()


def call_first(phone, person, number):
    """Call the only contact from home, and return there."""
    phone.modem.on_dial("busy", after=0.5)
    mark = phone.record.mark()
    person.open("contacts")
    person.row(1)
    person.row(0, first=PERSON)
    dialled = phone.record.wait("dial_attempt", 10, since=mark)
    if dialled.number != number:
        raise AssertionError(f"Dialled {dialled.number!r}, not {number!r}")
    phone.record.wait("released", 10, since=mark)
    phone.settled()
    phone.show("busy")
    person.end_call()
    phone.settled()
    person.back(2)
