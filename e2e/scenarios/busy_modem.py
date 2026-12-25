"""TEL-001, MSG-001: a text on its way never holds back a call.

Written from the requirement: emergency calls and hanging up must work while the
modem is busy with an SMS, whether or not it answers other commands meanwhile.
"""

import json
import time
from dataclasses import dataclass
from itertools import product
from pathlib import Path

from person import CLOCK, DURATION, KEYPAD, Person, ready

ACTIONS = ("answer and end", "dial", "dial and cancel")
FRIEND = "+15550100"
# The phone waits at most a second for the text. The rest allows for a slow host.
# A silent modem cannot hear anything before the text is finished.
LIMIT = 3.0


@dataclass(frozen=True)
class Busy:
    name: str
    kind: str
    silent: bool = False
    phase: str = ""
    action: str = ""


def cases(dataset: Path) -> list[Busy]:
    data = json.loads(dataset.read_text(encoding="utf-8"))
    if not set(data["actions"]) <= set(ACTIONS):
        raise ValueError("Unknown action")
    out = []
    for silent, phase, action in product(
        data["silent_modem"], ("before prompt", "after prompt"), data["actions"]
    ):
        mode = "silent" if silent else "answering"
        name = f"{action}, {phase}, {mode} modem"
        out.append(Busy(name, "text in flight", silent, phase, action))
    out += [
        Busy("hanging up fails twice", "hang up refused"),
        Busy("hanging up always fails", "hang up never works"),
        Busy("late result while another text waits", "late result"),
        Busy("late result while another text waits, silent modem", "late result", True),
    ]
    return out


def scenario(phone, case: Busy, references) -> None:
    ready(phone)
    person = Person(phone, KEYPAD)
    {
        "text in flight": text_in_flight,
        "hang up refused": hang_up_refused,
        "hang up never works": hang_up_refused,
        "late result": late_result,
    }[case.kind](phone, person, case, references)


def text_in_flight(phone, person, case, references):
    """Given a text that the modem takes twenty seconds over
    When a call comes in or the person dials 000
    Then the modem gets the command soon after the key, or as soon as it listens
    And a call that was cancelled does not go out later.
    """
    modem, before_prompt = phone.modem, case.phase == "before prompt"
    modem.silent_while_sending = case.silent
    modem.prompt_delay = 20.0 if before_prompt else 0.0
    modem.result_delay = 0.0 if before_prompt else 20.0
    write(phone, person, "44")
    phone.record.wait("command", 10, text=phone_text(phone, "AT+CMGS="))
    if not before_prompt:
        phone.record.wait("sms_submitted", 10)
    listens_at = time.time() + (20.0 if case.silent else 0.0)
    person.press("end")
    phone.show("text in flight")

    if case.action == "answer and end":
        mark = phone.record.mark()
        modem.ring(FRIEND)
        phone.changed_from(phone.glance(), [CLOCK])
        time.sleep(0.5)
        measured(phone, "answer", lambda: person.press("call"),
                 "answered_by_phone", listens_at, mark)  # fmt: skip
        phone.show("answered")
        # Keys do nothing for 0.4 s after a call screen changes.
        time.sleep(0.6)
        measured(phone, "hang up", lambda: person.press("end"),
                 "ended_by_phone", listens_at, mark)  # fmt: skip
        phone.show("ended")
        return
    mark = phone.record.mark()
    phone.press(*"000")
    if case.action == "dial":
        measured(phone, "dial 000", lambda: person.press("call"),
                 "dial_attempt", listens_at, mark)  # fmt: skip
        phone.show("dialled")
        numbers = [event.number for event in phone.record.find("dial_attempt")]
        if numbers != ["000"]:
            raise AssertionError(f"Dialled {numbers}, expected 000 once")
        return
    person.press("call")
    time.sleep(1.5)
    phone.show("calling")
    person.press("end")
    # Long enough for the modem to have caught up with everything.
    time.sleep(max(listens_at - time.time(), 0) + 12)
    phone.show("cancelled")
    if phone.modem.call is not None:
        raise AssertionError("A cancelled call to 000 is up")


def measured(phone, what, act, kind, listens_at, mark):
    """Do it, and note how long the modem had to wait for the command."""
    pressed = time.time()
    act()
    limit = max(listens_at - pressed, 0) + LIMIT
    event = phone.record.wait(kind, limit + 15, since=mark)
    phone.measurements[f"{what}, key to modem"] = event.at - pressed
    if event.at - pressed > limit:
        raise AssertionError(
            f"{what} took {event.at - pressed:.1f} s to reach the modem, "
            f"at most {limit:.1f} s is acceptable"
        )


def write(phone, person, strokes):
    """A message to a typed number, sent."""
    person.open("messages")
    person.row(0)
    person.row(0)
    phone.press(*"15550142", "select", "select")
    phone.settled()
    person.strokes(strokes)
    person.send()


def phone_text(phone, start, since=0, timeout=10):
    """The first command that starts this way."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        for event in phone.record.find("command", since):
            if event.text.startswith(start):
                return event.text
        time.sleep(0.05)
    raise AssertionError(f"The phone did not send {start} within {timeout} s")


def hang_up_refused(phone, person, case, references):
    """Given a call that the modem does not end when told
    When the person presses the red key
    Then the phone keeps trying, and says the call ended only when it has
    """
    never = case.kind == "hang up never works"
    mark = phone.record.mark()
    phone.modem.ring(FRIEND)
    phone.changed_from(phone.glance(), [CLOCK])
    time.sleep(0.5)
    person.press("call")
    phone.record.wait("answered_by_phone", 10, since=mark)
    phone.show("in a call")
    phone.modem.refuse_hang_up = 1000 if never else 2
    time.sleep(0.6)
    person.press("end")
    deadline = time.monotonic() + (20 if never else 30)
    while time.monotonic() < deadline and phone.modem.call:
        # Looked at before and after, as the call may end in between.
        screen = phone.glance()
        ended = references.approve is False and references.matches(
            "call-ended-number", screen, [CLOCK, DURATION]
        )
        if ended and phone.modem.call:
            phone.show("claims to have ended")
            raise AssertionError("The screen says the call ended, but the line is open")
        time.sleep(0.2)
    phone.show("after the red key")
    tries = len(phone.record.find("hang_up_refused", since=mark))
    phone.measurements["attempts to hang up"] = tries
    if never:
        if tries < 2:
            raise AssertionError(f"The phone tried to hang up only {tries} time(s)")
        return
    phone.record.wait("ended_by_phone", 1, since=mark)
    phone.look(references, "call-ended-number", [CLOCK, DURATION])


def late_result(phone, person, case, references):
    """Given a text whose result comes after the phone has given up on it
    When a second text is waiting for its own result, and never goes out
    Then the late result does not make the second one look sent.
    """
    phone.modem.silent_while_sending = case.silent
    phone.modem.result_delay = 66.0
    phone.modem.on_send(report=None)
    write(phone, person, "44")
    submitted = phone.record.wait("sms_submitted", 10)
    # The phone stops waiting after 60 seconds (modem.md).
    time.sleep(max(submitted.at + 61.5 - time.time(), 0))
    phone.press("up")
    phone.show("gave up on the first")
    phone.press("down", "down")
    mark = phone.record.mark()
    phone.modem.on_send("ignore")
    phone.press(*"66")
    time.sleep(1.2)
    phone.press("6", "6", "6", "select", "select")
    phone.record.wait("sms_sent", 20, text="H")
    phone.settled(still_for=2, ignore=[CLOCK])
    phone.show("after the late result")
    if phone.record.find("sms_sent", text="No", since=mark):
        raise AssertionError("The second text went out, so nothing was tested")
    time.sleep(62)
    phone.press("up", "down")
    # First text: sent late or failed, both are honest. Second: must be failed.
    phone.look(references, f"late-result{'-silent' * case.silent}", [CLOCK])
