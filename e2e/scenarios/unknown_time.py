"""MSG-001, LOC-001: what came without a time is neither missed nor given a made-up one."""

import json
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path

import words
from person import WAYS, Person, ready, ready_to_send
from scenarios.location_interval import start_sharing

# `is_known` in docs/architecture/clock.md: anything earlier is no time at all.
KNOWN_FROM = datetime.fromisoformat("2020-01-01T00:00:00+00:00")
UNKNOWN = "Time unknown"


@dataclass(frozen=True)
class Unknown:
    name: str
    way: str
    clock: str
    # For a text that came without a usable time.
    undated: tuple[str, str] | None
    others: tuple[tuple[str, str], ...]
    later: tuple[str, str]
    stamped: datetime
    # For a position that came without one.
    position: dict
    contact: tuple[str, str]


def cases(dataset: Path) -> list[Unknown]:
    data = json.loads(dataset.read_text(encoding="utf-8"))
    stamped = datetime.fromisoformat(data["stamped"])
    if stamped >= KNOWN_FROM:
        raise ValueError("That stamp counts as a known time, so nothing would be tested")
    plans = {f"text from {who}": tuple(text) for who, text in data["undated"].items()}
    plans["position"] = None
    return [
        Unknown(
            f"{plan}-{way}", way, data["clock"], undated,
            tuple(map(tuple, data["others"])), tuple(data["later"]), stamped,
            data["position"], tuple(data["contact"]),
        )
        for plan, undated in plans.items()
        for way in WAYS
    ]  # fmt: skip


def scenario(phone, case: Unknown, references) -> None:
    """Given texts with a time, and then one that the network stamped before 2020
    When the person looks at the conversations, also after a power cut
    Then that text is on top and unread, until a later one comes
    And it is the last of its conversation, and its time is called unknown.
    """
    phone.clock = case.clock
    person = Person(phone, case.way)
    if case.undated is None:
        return position_without_time(phone, person, case)
    ready(phone)
    now = datetime.fromisoformat(f"{case.clock}+00:00")
    for number, text in case.others:
        received(phone, number, text, now)
    number, text = case.undated
    received(phone, number, text, case.stamped)
    others = [said for other, said in case.others if other != number]
    person.open("messages")
    given_order(phone, "on top", [text, *reversed(others)])
    person.back()

    phone.cut_power_losing_unflushed_writes()
    ready(phone)
    unread = len(case.others) + 1
    phone.says("still unread", f"{unread} unread")
    person.open("messages")
    given_order(phone, "on top after a power cut", [text, *reversed(others)])
    received(phone, *case.later, now)
    given_order(phone, "below a later one", [case.later[1], text, *reversed(others)])
    person.top()
    person.row(2)
    before = [said for other, said in case.others if other == number]
    screen = phone.says("conversation", *before, text, UNKNOWN, never=("2019", "1970"))
    in_order(screen, [*before, text, UNKNOWN])
    person.back()
    person.back()
    # The later one came too, and a conversation is read as a whole.
    phone.says("the others unread", f"{unread + 1 - len([*before, text])} unread")


def received(phone, number, text, when):
    (part,) = phone.modem.deliver_sms(number, text, when=when)
    phone.record.wait("sms_acknowledged", 30, id=part)


def given_order(phone, step, texts):
    """The list of conversations shows these last texts, from top to bottom."""
    in_order(phone.says(step, *texts, never=("2019", "1970")), texts)


def in_order(screen, texts):
    """One of two readings has to show it, as in `words.judge`."""
    if not words.available():
        return
    try:
        judge_order(words.read(screen), texts)
    except AssertionError:
        judge_order(words.read(screen, words.ENGLISH_FIRST), texts)


def judge_order(lines, texts):
    places = []
    for text in texts:
        tops = [line.top for line in lines if words.plain(text) in words.plain(line.text)]
        if len(tops) != 1:
            raise AssertionError(f"{text!r} is there {len(tops)} times: {lines}")
        places += tops
    if places != sorted(places):
        raise AssertionError(f"Expected {texts} from top to bottom, not {lines}")


def position_without_time(phone, person, case):
    """Given a position that the modem gives without a time
    When the person shares it
    Then the text has the position and no time, not even a made-up one
    And once the modem knows the time of a position, the text has that.
    """
    where = case.position
    at = where["latitude"], where["longitude"], where["accuracy"]
    phone.modem.set_position(*at, 0)
    ready_to_send(phone)
    person.new_contact(*case.contact)
    start_sharing(phone, person)
    place = f"My location: {at[0]:.6f}, {at[1]:.6f} (within {at[2]} m)"
    given_text(phone, case.contact[1], place, 0)
    phone.says("shared", "Sharing is on", "Last sent", never=("1970",))
    phone.modem.set_position(*at, where["time"])
    mark = phone.record.mark()
    person.send_location_now()
    when = datetime.fromtimestamp(where["time"], timezone.utc)
    # A new phone is set to UTC.
    given_text(phone, case.contact[1], f"{place}\nAt {when:%Y-%m-%d %H:%M} UTC+00:00", mark)


def given_text(phone, number, text, since):
    sent = phone.record.wait("sms_sent", 20, since=since)
    if (sent.number, sent.text) != (number, text):
        raise AssertionError(f"Expected {text!r} to {number}, not {sent}")
