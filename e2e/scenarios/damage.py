"""REL-001, LOC-001: one damaged spot on the disk does not take the phone away."""

import json
import re
import time
from dataclasses import dataclass
from pathlib import Path

from disk import SECTOR, flip_bit
from person import CLOCK, HOME_CLOCK, KEYPAD, SHARING, Person, ready
from reading import Reader, read_conversation
from scenarios.incoming_sms import given_reader

FIRST, SECOND, THIRD = "+15550111", "+15550122", "+15550133"
TEXTS = {FIRST: "one 111 222", SECOND: "two 333 444", THIRD: "three 555 666"}
SPOTS = ("message", "contact", "disk header", "region header", "last change", "end marker")
# Holds nothing of the person's (Marker in storage-format.md).
HARMLESS = "end marker"


@dataclass(frozen=True)
class Damage:
    name: str
    spot: str
    bit: int


def cases(dataset: Path) -> list[Damage]:
    entries = json.loads(dataset.read_text(encoding="utf-8"))
    if not {entry["spot"] for entry in entries} <= set(SPOTS):
        raise ValueError("Unknown spot")
    return [Damage(f"{e['spot']}, bit {e['bit']}", **e) for e in entries]


def scenario(phone, case: Damage, references) -> None:
    """Given two contacts, three messages and location shared with one contact
    When one bit of a sector in use flips while the phone is off
    Then everything outside the damaged record is still there
    And the phone says that something was lost
    And location is no longer shared until the person agrees again
    But damage that loses nothing is not worth a word, and sharing goes on
    And calls and messages work.
    """
    phone.modem.set_position(-33.8568, 151.2153, 12, 1772600760)
    ready(phone)
    person = Person(phone, KEYPAD)
    reader = given_reader(phone, person, references)
    person.new_contact("Ada", "15550100")
    person.new_contact("Pat", "15550142")
    share_with_first(phone, person)
    phone.record.wait("sms_sent", 20)
    phone.settled(ignore=[CLOCK])
    person.back(2)
    for number, text in TEXTS.items():
        (part,) = phone.modem.deliver_sms(number, text)
        phone.record.wait("sms_acknowledged", 20, id=part)
    phone.show("before the damage")
    # The very last moments before a cut cannot be told from an interrupted write
    # (storage-format.md), so let the phone finish.
    time.sleep(5)
    phone.cut_power_losing_unflushed_writes()

    disk = phone.disk.read_bytes()
    phone.disk.write_bytes(flip_bit(disk, sector_of(disk, case.spot), case.bit))
    ready(phone)
    if case.spot == HARMLESS:
        time.sleep(2)
        phone.says("nothing lost", "Contacts", "Sharing location", never=("damaged",))
        then_all_is_there(phone, person, reader, list(TEXTS))
        return
    # The first screen has to say it. A person must not have to look for it.
    phone.look(references, f"damage-notice-{case.spot.replace(' ', '-')}",
               ("Some information was damaged", "Location sharing was turned off"),
               [CLOCK, HOME_CLOCK])  # fmt: skip
    # Put the news away. At home this key does nothing.
    phone.press("back")
    phone.settled()
    mark = phone.record.mark()
    phone.record.never("sms_submitted", 5, since=mark)
    if not phone.glance().crop((160, 2, 224, 40)).blank():
        raise AssertionError("Location still shows as shared")

    then_calls_and_messages_work(phone, person, mark)
    kept = [n for n in TEXTS if case.spot != "message" or n != SECOND]
    if case.spot == "last change":
        kept.remove(THIRD)
    then_all_is_there(phone, person, reader, kept)
    person.open("contacts")
    lost = "-one-lost" if case.spot == "contact" else ""
    says = ("Ada",) if lost else ("Ada", "Pat")
    phone.look(references, f"damage-contacts{lost}", ("New contact", *says), [CLOCK])


def then_all_is_there(phone, person, reader, kept):
    found = conversations(phone, person, reader)
    for number in kept:
        digits = "".join(re.findall("[0-9]", TEXTS[number]))
        if digits not in found:
            raise AssertionError(f"The message from {number} is gone. Found {found}")


def share_with_first(phone, person):
    person.open("settings")
    person.row(5)
    person.row(0, first=SHARING)
    person.row(0)
    person.left_label()
    person.press("down", "down", "select")
    phone.settled()
    person.confirm()


def sector_of(disk: bytes, spot: str) -> int:
    """Found by content alone, or by the layout in storage-format.md."""
    if spot == "disk header":
        return 0
    used = [
        at // SECTOR
        for at in range(0, len(disk), SECTOR)
        if any(disk[at : at + SECTOR])
    ]
    if spot == "region header":
        return next(s for s in used if disk[s * SECTOR :].startswith(b"\xffREGION1"))
    if spot == HARMLESS:
        return used[-1]
    words = {"message": TEXTS[SECOND], "contact": "Pat", "last change": TEXTS[THIRD]}
    at = disk.find(words[spot].encode())
    if at < 0:
        raise AssertionError(f"{words[spot]!r} is not on the disk, so nothing can be damaged")
    return at // SECTOR


def then_calls_and_messages_work(phone, person, mark):
    phone.modem.on_dial("busy", after=0.5)
    phone.press(*"000")
    person.call()
    phone.record.wait("dial_attempt", 15, since=mark, number="000")
    phone.record.wait("released", 10, since=mark)
    phone.settled()
    person.end_call()
    phone.settled()
    person.back()
    phone.modem.deliver_sms("+15550144", "777 888")
    phone.record.wait("sms_acknowledged", 30, since=mark)


def conversations(phone, person, reader: Reader) -> list[str]:
    """The digits of each conversation in the list, opened one by one."""
    person.open("messages")
    phone.show("conversations")
    found, count = [], len(TEXTS) + 3
    for at in range(count):
        phone.press("down", "select")
        phone.show(f"conversation {at + 1}")
        found.append(read_conversation(phone, person, reader))
        person.back()
    person.back()
    return found
