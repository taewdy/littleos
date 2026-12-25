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
    # How many different remains of the unflushed writes to try at each point.
    remains: int = 0


def cases(dataset: Path) -> list[Cuts]:
    out = []
    for entry in json.loads(dataset.read_text(encoding="utf-8")):
        moments, remains = tuple(entry.get("moments", ())), entry.get("remains", 0)
        if entry["kind"] not in KINDS or not (moments or remains):
            raise ValueError("Expected a known kind with moments or remains")
        # More contacts would not fit on the screen.
        if len(moments) > 4:
            raise ValueError("Expected at most four moments")
        name = " ".join([entry["kind"], *(f"{moment} s" for moment in moments)])
        out.append(Cuts(name, entry["kind"], moments, remains))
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
    phone.measurements["disk operations during the save"] = during
    seen, disks = set(), {}
    for point in range(before, len(entries) + 1):
        disks.setdefault(after_power_loss(base, entries[:point]), f"stopped at {point - before}")
        new_here = 0
        for seed in range(4000):
            # Most tears hit the unused end of a sector and change nothing.
            disk = after_power_loss(base, entries[:point], seed)
            if disk not in disks:
                disks[disk] = f"stopped at {point - before}, remains {seed}"
                new_here += 1
            if new_here == case.remains or not unflushed(entries[:point]):
                break
    phone.measurements["different disks tried"] = len(disks)
    if len(disks) < case.remains:
        raise AssertionError(f"Only {len(disks)} different disks came out of the cuts")
    for disk, step in disks.items():
        phone.disk.write_bytes(disk)
        seen.add(new in then_undamaged(phone, person, step, ["15550100"], new))
        phone.cut_power()
    if seen != {True, False}:
        raise AssertionError("The cuts did not reach from before to after the save")


def unflushed(entries) -> bool:
    return bool(entries) and not entries[-1].flags & FLUSH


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
