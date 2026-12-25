"""REL-001: losing power while saving is ordinary, and never looks like damage."""

import json
import time
from dataclasses import dataclass
from pathlib import Path

from disk import FLUSH, after_power_loss
from person import CLOCK, KEYPAD, SHARING, Person, ready

KINDS = ("while saving", "replayed")
# Long enough for the notice about damage to follow the first picture.
NOTICE = 2.0


@dataclass(frozen=True)
class Cuts:
    name: str
    kind: str
    # Seconds between the key that saves and the cut.
    moments: tuple[float, ...] = ()
    # How many points of the disk's log to stop at.
    points: int = 0


def cases(dataset: Path) -> list[Cuts]:
    out = []
    for entry in json.loads(dataset.read_text(encoding="utf-8")):
        moments, points = tuple(entry.get("moments", ())), entry.get("points", 0)
        if entry["kind"] not in KINDS or not (moments or points):
            raise ValueError("Expected a known kind with moments or points")
        out.append(Cuts(entry["kind"], entry["kind"], moments, points))
    return out


def scenario(phone, case: Cuts, references) -> None:
    """Given a phone with a contact, that shares its location
    When the power goes at different moments around a save
    And what was not flushed is lost, kept in part or torn
    Then the phone never says that something was damaged, and goes on sharing
    And what was there before is there, and the new contact is whole or absent.
    """
    phone.modem.set_position(-33.8568, 151.2153, 12, 1772600760)
    ready(phone)
    person = Person(phone, KEYPAD)
    person.new_contact("Ada", "15550100")
    share_with_first(phone, person)
    phone.record.wait("sms_sent", 20)
    person.back(2)
    if case.kind == "while saving":
        while_saving(phone, person, case)
    else:
        replayed(phone, person, case)


def while_saving(phone, person, case):
    kept = ["15550100"]
    for at, moment in enumerate(case.moments):
        new = f"155502{at:02d}"
        save_contact(person, new)
        time.sleep(moment)
        # In turn: nothing unflushed survives, or some of it, possibly torn.
        phone.cut_power_losing_unflushed_writes(seed=at if at % 2 else None)
        if new in then_undamaged(phone, person, f"cut after {moment} s", kept, new):
            kept.append(new)
    if len(kept) == 1:
        raise AssertionError("No contact was ever saved, so nothing was tested")


def replayed(phone, person, case):
    before = phone.log_length()
    new = "15550200"
    save_contact(person, new)
    time.sleep(3)
    base, entries = phone.cut_power_for_replay()
    during = len(entries) - before
    if not any(entry.flags & FLUSH for entry in entries[before:]):
        raise AssertionError("Nothing was flushed during the save")
    # Every point if there are few, else spread evenly, always with the last.
    points = sorted({before + round(during * at / case.points) for at in range(case.points + 1)})
    phone.measurements["disk operations during the save"] = during
    seen = set()
    for at, point in enumerate(points):
        phone.disk.write_bytes(
            after_power_loss(base, entries[:point], seed=at if at % 2 else None)
        )
        shown = then_undamaged(phone, person, f"stopped at {point - before}", ["15550100"], new)
        seen.add(new in shown)
        phone.cut_power()
    if seen != {True, False}:
        raise AssertionError("The cuts did not reach from before to after the save")


def then_undamaged(phone, person, step, kept, new):
    """Returns the numbers in the list of contacts, and leaves the phone at home."""
    ready(phone)
    time.sleep(NOTICE)
    phone.says(step, "Contacts", "Settings", "Sharing location", never=("damaged",))
    person.open("contacts")
    screen = phone.says(f"{step} contacts", "New contact", *kept)
    shown = [*kept, *[new] * (not phone.complaint(screen, (new,)))]
    person.back()
    return shown


def save_contact(person, number):
    """As far as the key that saves, without waiting for it to be done."""
    person.open("contacts")
    person.row(0)
    person.strokes("2")
    person.next_field()
    person.strokes(number)
    person.phone.settled(ignore=[CLOCK])
    person.press("soft left")


def share_with_first(phone, person):
    person.open("settings")
    person.row(5)
    person.row(0, first=SHARING)
    person.row(0)
    person.left_label()
    person.press("down", "down", "select")
    phone.settled()
    person.confirm()
