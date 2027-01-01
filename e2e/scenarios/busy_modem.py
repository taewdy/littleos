"""TEL-001, MSG-001: a text on its way never holds back a call.

Written from the requirement: emergency calls and hanging up must work while the
modem is busy with an SMS, whether or not it answers other commands meanwhile.
"""

import json
import time
from dataclasses import dataclass
from itertools import product
from pathlib import Path

from person import CLOCK, DURATION, KEYPAD, Person, ready_to_send, taps
from words import available, below, plain, read

ACTIONS = ("answer and end", "dial", "dial and cancel")
FRIEND = "+15550100"
# The phone waits at most a second for the text. The rest allows for a slow host.
# A silent modem cannot hear anything before the text is finished.
LIMIT = 3.0
# Bars or words at the top left, and the time below the first message.
SIGNAL, FIRST_TIME = (0, 0, 200, 44), (0, 238, 396, 32)
FIRST, SECOND = "Hello", "Next"
FAILED = ("Not delivered",)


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
    ready_to_send(phone)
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
        phone.says("answered", "In call", FRIEND)
        measured(phone, "hang up", lambda: person.press("end"),
                 "ended_by_phone", listens_at, mark)  # fmt: skip
        phone.says("ended", "Call ended", FRIEND)
        return
    mark = phone.record.mark()
    phone.press(*"000")
    if case.action == "dial":
        measured(phone, "dial 000", lambda: person.press("call"),
                 "dial_attempt", listens_at, mark)  # fmt: skip
        phone.says("dialled", "000", "End call", never=("Call ended",))
        numbers = [event.number for event in phone.record.find("dial_attempt")]
        if numbers != ["000"]:
            raise AssertionError(f"Dialled {numbers}, expected 000 once")
        return
    person.press("call")
    time.sleep(1.5)
    phone.says("calling", "000")
    person.press("end")
    # Long enough for the modem to have caught up with everything.
    time.sleep(max(listens_at - time.time(), 0) + 12)
    phone.says("cancelled", never=("Calling", "Ringing", "In call", "Still trying", "End call"))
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
    phone.says("in a call", "In call", FRIEND)
    phone.modem.refuse_hang_up = 1000 if never else 2
    person.press("end")
    deadline = time.monotonic() + (20 if never else 30)
    while time.monotonic() < deadline and phone.modem.call:
        # Looked at before and after, as the call may end in between.
        screen = phone.glance()
        if says_ended(phone, screen) and phone.modem.call:
            phone.show("claims to have ended")
            raise AssertionError("The screen says the call ended, but the line is open")
        time.sleep(0.2)
    tries = len(phone.record.find("hang_up_refused", since=mark))
    phone.measurements["attempts to hang up"] = tries
    if never:
        if tries < 2:
            raise AssertionError(f"The phone tried to hang up only {tries} time(s)")
        phone.says("still up", "Ending", "trying to end the call", never=("Call ended",))
        return
    phone.record.wait("ended_by_phone", 1, since=mark)
    # A normal end puts itself away after five seconds.
    phone.look(references, "call-ended-number", ("Call ended", FRIEND), [CLOCK, DURATION])


def says_ended(phone, screen) -> bool:
    return bool(phone.complaint(screen, never=("Call ended",)))


def late_result(phone, person, case, references):
    """Given a text whose result comes after the phone has given up on it
    When a second text is waiting in the same conversation, and never goes out
    Then the late result belongs to the first text alone
    And the second never looks sent, and in the end says that it was not.
    """
    phone.modem.silent_while_sending = case.silent
    phone.modem.result_delay = 75.0
    phone.modem.on_send(report=None)
    write(phone, person, taps(FIRST))
    submitted = phone.record.wait("sms_submitted", 10)
    # The phone stops waiting after 60 seconds, and still knows a late result
    # two minutes later (modem.md).
    stay_awake(phone, submitted.at + 62 - time.time())
    states(phone, "gave up on the first", {FIRST: FAILED})
    mark = phone.record.mark()
    phone.modem.on_send("ignore")
    person.strokes(taps(SECOND))
    person.send()
    states(phone, "second is waiting", {FIRST: FAILED, SECOND: ("Sending",)})
    phone.record.wait("sms_sent", 20, text=FIRST)
    states(phone, "after the late result", {FIRST: ("Sent",), SECOND: ("Sending",)})
    # The second may be handed over now, but the network never confirms it.
    stay_awake(phone, 70)
    if phone.record.find("sms_sent", text=SECOND, since=mark):
        raise AssertionError("The second text went out, so nothing was tested")
    states(phone, "in the end", {FIRST: ("Sent",), SECOND: FAILED})
    name = f"late-result{'-silent' * case.silent}"
    # A modem that was silent for so long may still be shown as missing.
    ignore = [CLOCK, FIRST_TIME, *[SIGNAL] * case.silent]
    phone.look(references, name, (FIRST, SECOND, "Not delivered. Select to try again."), ignore)


def stay_awake(phone, seconds):
    """Keep the display lit, which goes dark after a minute without a key."""
    until = time.time() + seconds
    while (left := until - time.time()) > 0:
        phone.press("up", "down")
        time.sleep(min(left, 20))


def states(phone, step, wanted):
    """Each message must have its own state right below it."""
    if not available():
        phone.words_unchecked += 1
        return phone.show(step)
    deadline = time.monotonic() + 8
    while True:
        lines = read(phone.settled())
        try:
            shown = {text: below(lines, text) for text in wanted}
            wrong = [
                f"{text!r} says {shown[text]!r}, not {allowed}"
                for text, allowed in wanted.items()
                if not is_state(shown[text], allowed)
            ]
        except AssertionError as error:
            wrong = [str(error)]
        if not wrong or time.monotonic() > deadline:
            break
        time.sleep(0.2)
    phone.show(step)
    if wrong:
        raise AssertionError(f"{step}: {'; '.join(wrong)}")


def is_state(line, allowed) -> bool:
    """The line is a time and a state. "Not delivered" must not pass for "Delivered"."""
    words = "".join(c for c in plain(line) if c.isalpha())
    return any(words.startswith("".join(c for c in plain(state) if c.isalpha())) for state in allowed)
