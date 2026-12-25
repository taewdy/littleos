"""UI-001: every appearance can be chosen, lasts, and shows the main things."""

import json
from dataclasses import dataclass
from pathlib import Path

from person import CLOCK, DURATION, LIST, WAYS, Person, home_picture, ready

# In the order of the list.
THEMES = ("light", "dark", "terminal")


@dataclass(frozen=True)
class Theme:
    name: str
    way: str
    theme: str
    tour: bool


def cases(dataset: Path) -> list[Theme]:
    data = json.loads(dataset.read_text(encoding="utf-8"))
    if not set(data["themes"]) | {data["tour"]} <= set(THEMES):
        raise ValueError("Unknown theme")
    out = [Theme(f"{t}-{way}", way, t, False) for t in data["themes"] for way in WAYS]
    return out + [Theme(f"{data['tour']} tour-{way}", way, data["tour"], True) for way in WAYS]


def scenario(phone, case: Theme, references) -> None:
    """Given a new phone
    When the person chooses an appearance
    Then it takes effect, is named in the settings and survives a power cut
    And calls, Korean texts, contacts and shared location can be seen in it.
    """
    ready(phone)
    person = Person(phone, case.way)
    person.open("settings")
    person.row(2)
    # A new phone is light, so choosing that means coming back to it.
    for theme in ("dark", "light") if case.theme == "light" else (case.theme,):
        before = phone.settled()
        at = THEMES.index(theme)
        if person.by_touch:
            person.tap(240, LIST + 92 * at)
        else:
            person.press("up", "up", *["down"] * at, "select")
        phone.changed_from(before, [CLOCK])
    phone.look(references, f"theme-{case.theme}", [CLOCK])
    person.back(2)
    home_picture(phone, references, f"theme-{case.theme}-home")
    phone.cut_power_losing_unflushed_writes()
    ready(phone)
    home_picture(phone, references, f"theme-{case.theme}-home")
    if case.tour:
        tour(phone, person, case, references)


def tour(phone, person, case, references):
    prefix = f"tour-{case.theme}"
    phone.modem.set_position(-33.8568, 151.2153, 12, 1772600760)
    person.new_contact("Pat", "15550100")
    person.open("contacts")
    phone.look(references, f"{prefix}-contacts", [CLOCK])
    person.back()

    phone.modem.ring("15550100")
    phone.look(references, f"{prefix}-incoming", [CLOCK])
    person.answer()
    phone.record.wait("answered_by_phone", 8)
    phone.look(references, f"{prefix}-in-call", [CLOCK, DURATION])
    person.end_call()
    phone.record.wait("ended_by_phone", 8)
    phone.look(references, f"{prefix}-ended", [CLOCK, DURATION])
    person.end_call()
    phone.settled()

    (part,) = phone.modem.deliver_sms("15550100", "안녕하세요")
    phone.record.wait("sms_acknowledged", 20, id=part)
    home_picture(phone, references, f"{prefix}-unread")
    person.open("messages")
    person.row(1)
    for _ in range(3):
        person.left_label()
    person.strokes("0125 5221088128211 0223")
    phone.show("written")
    person.send()
    sent = phone.record.wait("sms_sent", 20)
    if sent.text != "안녕하세요":
        raise AssertionError(f"Sent {sent.text!r}")
    phone.look(references, f"{prefix}-conversation-{case.way}",
               [CLOCK, (0, 238, 250, 32), (0, 320, 326, 50)], 15, news=4)  # fmt: skip
    person.back(2)

    person.open("settings")
    person.row(5)
    person.row(0, first=366)
    person.row(0)
    person.left_label()
    if person.by_touch:
        person.tap(240, 556)
    else:
        person.press("down", "down", "select")
    phone.settled()
    person.confirm(y=314)
    phone.record.wait("position_read", 15)
    phone.show("sharing")
    person.back(2)
    home_picture(phone, references, f"{prefix}-sharing")
