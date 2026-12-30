"""REL-001, TEL-001: a service that stops answering never keeps a call up or the phone down.

Only for the separate crash-test image, where a digit on the serial line makes a service
loop for ever. The shipped image has no such input.
"""

import json
import threading
import time
from collections import Counter
from dataclasses import dataclass
from pathlib import Path

import words
from person import CLOCK, DURATION, KEYPAD, WAYS, Person, home_picture, ready
from scenarios.crash import Crash, given_moment, then_phone_works

SERVICES = {"data": b"5", "phone": b"6", "location": b"7", "ui": b"8"}
# Seconds of CPU time a program may take before it is ended, from "Programs that stop
# answering" in docs/architecture/virtual-phone.md.
TURN_LIMIT = {"data": 5.0, "phone": 2.0, "location": 2.0, "ui": 3.0}
CALLS = ("active", "incoming", "outgoing")
PRESSES = ("before", "after")
ENDINGS = ("end again", "close at the end", "close while ending")

# Longest acceptable time from the key to the modem getting the hang-up. The documents
# give the parts, not the sums. These come from them and not from measurements. Each has
# 1 s for the modem dialogue and a busy machine.
HANG_UP_WITHIN = {
    # 2 s until it is ended, 0.1 s until init starts it, and up to 2 s until the
    # interface asks again, as it waits 1/4, 1/2, 1 and 2 s between tries.
    "phone": 5.1,
    # The phone service waits at most 2 s for data during a call (modem.md).
    "data": 3.0,
    # A read by the interface that was under way takes at most 1.5 s.
    "location": 2.5,
    # Counted from the first press after the interface is back.
    "ui": 2.5,
}
# Longest pause before init starts a phone service that keeps failing
# (docs/architecture/service-lifecycle.md).
LONGEST_PAUSE = 2.0
# From the end of the last hang: that pause, up to 2 s until the interface asks again,
# and 1 s for the modem dialogue and a busy machine.
AFTER_THE_LAST_HANG = LONGEST_PAUSE + 3.0
# "Couldn't end the call" comes after 60 s without a sign of ending.
GIVES_UP = (59.0, 65.0)

CALLER, OTHER, DIALLED = "+15550199", "+15550123", "15550142"
PAT = "15550100"
IN_CALL = ("End call", "Decline", "Ending")
# "3:06 pm" takes more room than "15:06" in the approved picture, and moves the sharing
# sign beside it, whose words are checked instead.
SIGN_AND_CLOCK = (140, 0, 340, 44)
UNTIMED = [CLOCK, DURATION]
NOT_ENDED = ("Couldn't end the call", "It may still be on")


@dataclass(frozen=True)
class Hang:
    name: str
    kind: str
    service: str
    way: str
    call: str = ""
    press: str = ""
    sharing: bool = False
    ending: str = ""


def cases(dataset: Path) -> list[Hang]:
    data = json.loads(dataset.read_text(encoding="utf-8"))
    known = (
        (data["ending"]["calls"], CALLS), (data["ending"]["press"], PRESSES),
        (data["others_in_call"], ("data", "location", "ui")),
        (data["another_caller"], ("active", "incoming")),
        (data["never_answers"], ENDINGS), (data["idle"]["services"], SERVICES),
    )  # fmt: skip
    if any(not set(given) <= set(allowed) for given, allowed in known):
        raise ValueError("Unknown service, call, press or ending")
    out = []
    for way in WAYS:
        for call in data["ending"]["calls"]:
            for press in data["ending"]["press"]:
                name = f"phone hangs {press} the press, {call} call, {way}"
                out.append(Hang(name, "ending", "phone", way, call, press))
        for service in data["others_in_call"]:
            name = f"{service} hangs in a call, {way}"
            out.append(Hang(name, "other service", service, way, "active", "after"))
        for call in data["another_caller"]:
            name = f"another caller while phone hangs, {call} call, {way}"
            out.append(Hang(name, "another caller", "phone", way, call, "after"))
        for ending in data["never_answers"]:
            name = f"phone keeps hanging, {ending}, {way}"
            out.append(Hang(name, "never answers", "phone", way, "active", "after", ending=ending))
    for at, service in enumerate(data["idle"]["services"]):
        for sharing in data["idle"]["sharing"]:
            way = WAYS[(at + sharing) % 2]
            name = f"{service} hangs idle{', sharing' * sharing}, {way}"
            out.append(Hang(name, "idle", service, way, sharing=sharing))
    return out


def scenario(phone, case: Hang, references) -> None:
    {
        "ending": ending,
        "other service": other_service,
        "another caller": another_caller,
        "never answers": never_answers,
        "idle": idle,
    }[case.kind](phone, Person(phone, case.way), case, references)


# Proof that a service hung


def stuck_at(stops):
    """The address where a program is stopped again and again, and when that was.

    While one program loops, nearly every interrupt finds it at the same instruction,
    ten times a second. A healthy phone sleeps, or is found at many places.
    """
    if len(stops) < 5:
        return None
    place, times = Counter(at for _, at in stops).most_common(1)[0]
    if times < 5 or times < 0.6 * len(stops):
        return None
    when = [time for time, at in stops if at == place]
    return place, when[0], when[-1]


class Stuck:
    """Makes a service loop, and shows from QEMU's log that it did and was ended."""

    def __init__(self, phone, service):
        self.phone, self.service, self.typed = phone, service, time.time()
        self.mark = phone.record.mark()
        phone.type_on_serial(SERVICES[service])

    def wait_until_stuck(self):
        deadline = time.monotonic() + 3
        while not (found := stuck_at(self.phone.interrupted(self.typed))):
            self.phone.check()
            if time.monotonic() > deadline:
                raise AssertionError(f"{self.service} did not hang, so nothing was tested")
            time.sleep(0.02)
        self.place = found[0]

    def going_on(self):
        """Whether it was still looping a moment ago. Interrupts come every 0.1 s."""
        return any(at == self.place for _, at in self.phone.interrupted(time.time() - 0.3))

    def last(self):
        """When it was last found looping."""
        return max(t for t, at in self.phone.interrupted(self.typed) if at == self.place)

    def wait_until_ended(self):
        """It was ended at its limit, and not much before or after."""
        limit = TURN_LIMIT[self.service]
        deadline = time.monotonic() + limit + 10
        while self.going_on():
            self.phone.check()
            if time.monotonic() > deadline:
                raise AssertionError(f"{self.service} still loops, nothing ended it")
            time.sleep(0.05)
        when = [t for t, at in self.phone.interrupted(self.typed) if at == self.place]
        lasted = when[-1] - when[0]
        self.phone.measurements[f"{self.service} looped for"] = lasted
        if not limit - 0.5 <= lasted <= limit + 1.5:
            raise AssertionError(f"{self.service} looped for {lasted:.1f} s, its limit is {limit} s")
        self.check_who()

    def check_who(self):
        """Only the phone service talks to the modem, and does so anew when started."""
        if self.service == "phone":
            self.phone.record.wait("command", 10, since=self.mark, text="ATE0")
            return
        self.phone.record.never("command", 1, since=self.mark, text="ATE0")


# Calls


def given_call(phone, person, call):
    """The number of a call that has reached this state."""
    if call == "outgoing":
        phone.modem.on_dial("ignore")
        person.dial(DIALLED)
        person.call()
        phone.record.wait("dial_attempt", 10, number=DIALLED)
        phone.says("ringing", "Ringing", DIALLED)
        return DIALLED
    phone.modem.ring(CALLER)
    phone.says("incoming", "Incoming call", CALLER)
    if call == "active":
        person.answer()
        phone.record.wait("answered_by_phone", 10)
        phone.says("in a call", "In call", CALLER)
    return CALLER


def ended_kind(call):
    return "rejected_by_phone" if call == "incoming" else "ended_by_phone"


def hung_up(phone, kind, number, pressed, limit, mark):
    """Wait for the modem to end the call, watching the screen meanwhile.

    Returns how long it took and the screens that were seen for a while before that.
    The words are read afterwards, as reading takes longer than some of them last.
    """
    seen = []
    while not (found := phone.record.find(kind, since=mark, number=number)):
        phone.check()
        screen, now = phone.glance(), time.time()
        if seen and seen[-1][0].without(UNTIMED) == screen.without(UNTIMED):
            seen[-1][2] = now
        else:
            seen.append([screen, now, now])
        if now > pressed + limit + 20:
            phone.show("never hung up")
            raise AssertionError(
                f"One press did not end the call within {limit + 20:.0f} s. "
                f"The modem saw: {phone.record.summary(mark)}"
            )
        time.sleep(0.03)
    at = found[0].at
    phone.measurements["press to hang-up at the modem"] = at - pressed
    lasting = [screen for screen, first, last in seen if last < at and last - first >= 0.3]
    for screen in lasting:
        if wrong := phone.complaint(screen, never=("Call ended", "Call declined")):
            phone.keep("claims to have ended", screen)
            raise AssertionError(f"The call is shown as over, but the line is open: {wrong}")
    return at - pressed, lasting


def says_ending(phone, references, name, screens, number):
    """One of the screens before the hang-up must be the approved one, and say so."""
    wrong, right = "The screen did not stay still before the hang-up", []
    for screen in screens:
        if complaint := phone.complaint(screen, ("Ending", number)):
            wrong = complaint
        else:
            right.append(screen)
    if not right:
        for screen in screens[-1:]:
            phone.keep(f"{name}-wrong", screen)
        raise AssertionError(f"{name}: {wrong}")
    # Close may appear while it waits, so there can be more than one.
    approved = [screen for screen in right if references.matches(name, screen, UNTIMED)]
    phone.keep(name, (approved or right)[0])
    references.check(name, (approved or right)[0], phone.results, UNTIMED)


def in_time(took, limit):
    if took > limit:
        raise AssertionError(f"The hang-up took {took:.1f} s, at most {limit} s is expected")


def unlock(phone, person):
    """The lock screen comes when the call has left the screen, and shows for 10 s."""
    phone.says("locked", "Hold to unlock", never=IN_CALL, timeout=20)
    if not person.by_touch:
        return person.press("select", hold=0.8)
    person.tap(240, 630, hold=0.8)


def then_free_again(phone, person, over):
    """The call leaves the screen by itself and the phone works.

    The interface believes "no call" from a restarted service after 5 seconds, and a
    normal end closes itself after another 5.
    """
    phone.says("home again", "Contacts", "Settings", never=IN_CALL, timeout=20)
    phone.measurements["hang-up to home screen"] = time.time() - over
    then_phone_works(phone, person)


def ending(phone, person, case, references):
    """Given a call
    When the person presses the red key or button once, and the phone service hangs
      just before that or after it has tried and failed to hang up
    Then the modem gets the hang-up without another press
    And the screen says "Ending" and never that the call is over before it is
    And afterwards the phone works.
    """
    ready(phone)
    number, kind = given_call(phone, person, case.call), ended_kind(case.call)
    if case.call == "incoming":
        time.sleep(0.5)
    mark = phone.record.mark()
    if case.press == "before":
        # The service accepts the wish, but dies before it can come true.
        phone.modem.refuse_hang_up = 1
        pressed = time.time()
        person.end_call()
        phone.record.wait("hang_up_refused", 5, since=mark)
        stuck = Stuck(phone, "phone")
        stuck.wait_until_stuck()
    else:
        stuck = Stuck(phone, "phone")
        stuck.wait_until_stuck()
        pressed = time.time()
        person.end_call()
    if not stuck.going_on() or phone.record.find(kind, since=mark):
        raise AssertionError("The press and the hang did not meet, so nothing was tested")
    limit = HANG_UP_WITHIN["phone"]
    took, screens = hung_up(phone, kind, number, pressed, limit, mark)
    over = time.time()
    stuck.wait_until_ended()
    name = f"hang-ending-{case.call}-{case.press}"
    if (case.call, case.press) == ("incoming", "after"):
        # A touched button gets the focus, while the red key leaves it on Answer.
        name += f"-{person.way}"
    says_ending(phone, references, name, screens, number)
    if case.call == "outgoing":
        # The number stays in the dialler, to be tried again.
        phone.says("dialler again", DIALLED, "Save", never=IN_CALL, timeout=20)
        person.back(2 if person.by_touch else 1)
    then_free_again(phone, person, over)
    in_time(took, limit)


def other_service(phone, person, case, references):
    """Given an active call
    When another service hangs and the person presses End once
    Then the call ends as quickly as the documents promise
    But if the interface itself hangs, that press may be lost (interface.md), the call
      stays on the screen, and a press after it is back ends it.
    """
    ready(phone)
    number = given_call(phone, person, "active")
    mark = phone.record.mark()
    stuck = Stuck(phone, case.service)
    stuck.wait_until_stuck()
    pressed = time.time()
    person.end_call()
    if not stuck.going_on():
        raise AssertionError("The press and the hang did not meet, so nothing was tested")
    limit = HANG_UP_WITHIN[case.service]
    if case.service == "ui":
        stuck.wait_until_ended()
        phone.first_picture()
        early = phone.record.find("ended_by_phone", since=mark)
        phone.measurements["press while ui hung"] = "ended the call" if early else "was lost"
        if not early:
            phone.says("the call is back", "In call", "End call", number)
            pressed = time.time()
            person.end_call()
    took, _ = hung_up(phone, "ended_by_phone", number, pressed, limit, mark)
    over = time.time()
    if case.service != "ui":
        stuck.wait_until_ended()
    if case.service == "ui" and not early and person.way == KEYPAD:
        # The restarted interface got the lost press before it knew of the call. On the
        # home screen the red key locks the phone, so that is where it is afterwards.
        unlock(phone, person)
    then_free_again(phone, person, over)
    in_time(took, limit)


def another_caller(phone, person, case, references):
    """Given a call that the person ends while the phone service hangs
    When that caller gives up meanwhile and somebody else calls
    Then the new call rings, is not declined, and can be answered.
    """
    ready(phone)
    given_call(phone, person, case.call)
    if case.call == "incoming":
        time.sleep(0.5)
    mark = phone.record.mark()
    stuck = Stuck(phone, "phone")
    stuck.wait_until_stuck()
    person.end_call()
    phone.modem.hang_up()
    phone.modem.ring(OTHER)
    if not stuck.going_on() or phone.record.find(ended_kind(case.call), since=mark):
        raise AssertionError("The new call did not come during the hang, so nothing was tested")
    stuck.wait_until_ended()
    phone.says("another caller", "Incoming call", OTHER, never=("Ending",), timeout=10)
    # Longer than the 5 s for which the interface doubts what it hears.
    phone.record.never("rejected_by_phone", 8, since=mark)
    if phone.record.find("ended_by_phone", since=mark) or phone.modem.call is None:
        raise AssertionError("The new call was ended by the earlier press")
    phone.says("still ringing", "Incoming call", OTHER)
    person.answer()
    phone.record.wait("answered_by_phone", 10, since=mark, number=OTHER)
    phone.says("answered", "In call", OTHER)
    pressed = time.time()
    person.end_call()
    phone.record.wait("ended_by_phone", 10, since=mark, number=OTHER)
    then_free_again(phone, person, pressed)


class KeepHanging:
    """The phone service hangs again each time it is started, before it can do anything."""

    def __init__(self, phone):
        self.phone, self._stop = phone, threading.Event()
        self._thread = threading.Thread(target=self._run, daemon=True)

    def _run(self):
        # Hanging it again while it hangs changes nothing. Between two runs it applies
        # to the next, and the shortest pause between them is 0.1 s.
        while not self._stop.wait(0.03):
            self.phone.type_on_serial(SERVICES["phone"])

    def __enter__(self):
        self._thread.start()
        return self

    def __exit__(self, *_):
        self._stop.set()
        self._thread.join()


def never_answers(phone, person, case, references):
    """Given an active call, and a phone service that hangs whenever it starts
    When the person presses End once
    Then the screen says "Ending", and after 60 seconds that the call may still be on,
      with End call and Close
    And once the service works, End call or the call's own screen still ends the call
    And if the person closed the screen and the display went dark, it lights again
    And a person who closed the screen while it was ending need not press again.
    """
    ready(phone)
    number = given_call(phone, person, "active")
    mark = phone.record.mark()
    stuck = Stuck(phone, "phone")
    with KeepHanging(phone):
        stuck.wait_until_stuck()
        pressed = time.time()
        person.end_call()
        phone.look(references, "hang-ending-close",
                   ("Phone not ready", "Ending", "Close", number),
                   UNTIMED)  # fmt: skip
        if case.ending == "close while ending":
            close(phone, person)
            phone.says("closed while ending", "Contacts", "Settings", never=IN_CALL)
        else:
            wait_until_given_up(phone, person, pressed)
            phone.look(references, "hang-not-ended",
                       (*NOT_ENDED, "End call", "Close", number), UNTIMED,
                       never=("Call ended",))  # fmt: skip
        if phone.modem.call is None or phone.record.find("command", since=mark, text="AT+CHUP"):
            raise AssertionError("The service did not hang all the time, so nothing was tested")
        if case.ending == "close at the end":
            close(phone, person)
            phone.says("closed", "Contacts", "Settings", never=IN_CALL)
            wait_until_dark(phone)
    if case.ending == "end again":
        pressed = time.time()
        person.end_call()
    elif case.ending == "close at the end":
        wait_for_call_screen(phone, person, mark, number)
        pressed = time.time()
        person.end_call()
    kind = "ended_by_phone"
    took, _ = hung_up(phone, kind, number, pressed, LONGEST_PAUSE + 10, mark)
    over = time.time()
    if case.ending == "close at the end":
        # The service works again by then, so only the press counts. A phone that went
        # dark is locked, also after the call.
        unlock(phone, person)
        then_free_again(phone, person, over)
        return in_time(took, HANG_UP_WITHIN["ui"])
    # The last digit typed makes the service hang once more. Only then may it work.
    waited = pressed + took - stuck.last()
    phone.measurements["end of the last hang to hang-up"] = waited
    then_free_again(phone, person, over)
    in_time(waited, AFTER_THE_LAST_HANG)


def wait_until_dark(phone):
    """The display sleeps after a minute without a key (interface.md)."""
    deadline = time.monotonic() + 75
    while not phone.glance().blank():
        phone.check()
        if time.monotonic() > deadline:
            raise AssertionError("The display never went dark, so nothing was tested")
        time.sleep(0.2)


def wait_for_call_screen(phone, person, mark, number):
    """The service finds the call when it starts again, and the interface shows it.

    It asks at least every 15 s, and lights the display if that is dark (interface.md).
    Nobody touches the phone meanwhile.
    """
    # One pause may follow the last hang, and one may come before it.
    phone.record.wait("command", 2 * LONGEST_PAUSE + 10, since=mark, text="AT+CLCC")
    back = time.time()
    phone.says("the call is back, on a lit display", "In call", "End call", number, timeout=17)
    phone.measurements["service back, to the call on the screen"] = time.time() - back


def close(phone, person):
    """Close is above End call, which has the focus."""
    if person.by_touch:
        phone.tap_label("Close", (240, 636))
    else:
        person.press("up", "select")


def wait_until_given_up(phone, person, pressed):
    """Keep the display lit, which a call lets go dark after 30 seconds."""
    lit = time.time()
    while True:
        screen = phone.glance()
        if not phone.complaint(screen, NOT_ENDED[:1]) and words.available():
            break
        after = time.time() - pressed
        if after > GIVES_UP[1] + 10:
            phone.show("never gave up")
            raise AssertionError("The phone never said that it couldn't end the call")
        if wrong := phone.complaint(screen, never=("Call ended",)):
            raise AssertionError(wrong)
        if not words.available() and after > GIVES_UP[1]:
            break
        if time.time() - lit > 15:
            person.press("left") if person.way == KEYPAD else person.tap(240, 300)
            lit = time.time()
        time.sleep(0.2)
    after = time.time() - pressed
    phone.measurements["press to couldn't end the call"] = after
    if not GIVES_UP[0] <= after <= GIVES_UP[1]:
        raise AssertionError(f"The phone gave up after {after:.0f} s, not 60")


# No call


def idle(phone, person, case, references):
    """Given a phone with a contact, a message and a changed setting, sharing or not
    When a service hangs
    Then it is ended and the phone works again
    And everything stored is still there, also after the power is cut
    And sharing is as it was, and nothing was sent because of the hang.
    """
    phone.clock = "2026-03-04T15:06:00"
    phone.modem.set_position(-33.8568, 151.2153, 12, 1772600760)
    ready(phone)
    person.new_contact("Pat", PAT)
    phone.modem.deliver_sms(CALLER, "Hello")
    phone.record.wait("sms_acknowledged", 20)
    person.open("settings")
    person.row(3)
    phone.says("setting changed", "24-hour clock", "3:0", never=("15:0",))
    person.back()
    if case.sharing:
        given_moment(phone, person, Crash("", "", "sharing", case.way))
    mark = phone.record.mark()
    stuck = Stuck(phone, case.service)
    stuck.wait_until_stuck()
    phone.show("during the hang")
    stuck.wait_until_ended()
    phone.record.never("sms_submitted", 5, since=mark)
    then_all_kept(phone, person, case, references, "", "1 unread")
    then_phone_works(phone, person)
    phone.cut_power_losing_unflushed_writes()
    ready(phone)
    then_all_kept(phone, person, case, references, "-later", "2 unread")
    if phone.record.find("sms_sent", since=mark):
        raise AssertionError("The phone sent a text by itself")


def then_all_kept(phone, person, case, references, later, unread):
    """From the home screen and back to it, without opening the messages."""
    shared = "-sharing" * case.sharing
    shown, never = (("Sharing location",), ()) if case.sharing else ((), ("Sharing",))
    home_picture(phone, references, f"crash-home{shared}{later}", unread, *shown,
                 timeout=20, never=never)  # fmt: skip
    person.open("contacts")
    says = ("New contact", "Pat", PAT)
    if later:
        # The approved picture is from then, with two unread messages in its top line.
        phone.look(references, f"crash-contacts{shared}", (*says, *shown), [SIGN_AND_CLOCK],
                   never=never)  # fmt: skip
    else:
        phone.says("contacts", *says, *shown, never=never)
    person.back()
    person.open("messages")
    phone.says(f"messages{later}", "Hello", CALLER)
    person.back()
    person.open("settings")
    phone.says(f"settings{later}", "24-hour clock", "3:", never=("15:",))
    person.back()
