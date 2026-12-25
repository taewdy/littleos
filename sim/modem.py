"""A simulated modem and the network behind it. It never contacts a real network.

The command side follows 3GPP TS 27.007 V18.6.0 and TS 27.005 V18.0.0 in PDU
mode, and docs/architecture/modem.md for the parts 3GPP leaves open, including the
invented AT+LGNSS?. Time comes from `clock`, so tests can run it without waiting. Methods are
safe to call from any thread.
"""

import heapq
import itertools
import re
import threading
import time
from collections import deque
from dataclasses import dataclass
from datetime import datetime, timezone

import gsm
from record import Record

EMERGENCY = {"000", "08", "110", "112", "118", "119", "911", "999"}
SERVICE_CENTRE = "+15550199"
CREG = {
    "home": 1, "searching": 2, "denied": 3, "roaming": 5,
    "sms_only": 6, "sms_only_roaming": 7,
}  # fmt: skip
REPORTS = {"delivered": 0x00, "failed": 0x46}
MAX_LINE = 2048


class Refused(Exception):
    """The other party asked for something the network could not do."""


class CommandError(Exception):
    """A final result other than OK."""


@dataclass
class Call:
    number: str
    incoming: bool
    state: str
    silent_clip: bool = False


@dataclass
class Item:
    """A TPDU waiting in the service centre for this phone."""

    id: int
    kind: str
    tpdu: bytes
    number: str
    retry_at: float = 0.0


@dataclass
class Sending:
    action: str = "accept"
    report: str | None = "delivered"
    report_after: float = 1.0
    code: int = 38


class Modem:
    ring_interval = 3.0
    alert_after = 1.0
    no_answer_after = 60.0
    acknowledge_within = 15.0
    retry_after = 10.0
    # A slow modem: seconds before the "> " prompt, and before the result of an SMS.
    prompt_delay = result_delay = 0.0
    # Some modems answer nothing else until an SMS they are sending is finished.
    silent_while_sending = False
    # How many times hanging up fails and leaves the call up.
    refuse_hang_up = 0
    # From the test network 001-01, which belongs to nobody.
    imsi = "001010000000001"

    def __init__(self, clock=time.monotonic):
        self.clock = clock
        self.lock = threading.RLock()
        self.record = Record()
        self.wake = lambda: None
        self.sim_ready = True
        self.registration = "home"
        self.signal = 20
        self.fix = None
        self.receiver_present = True
        self.short_ccwa = False
        self.broadcast = 1
        self.link_up = False
        self.call = self.waiting = None
        self.cause = "none"
        self.dial_plan = ("manual", 0.0, "")
        self.send_plan = Sending()
        self.queue = deque()
        self.stored = {}
        self.held = []
        self.partials = {}
        self._timers = []
        self._ids = itertools.count(1)
        # Not zero, so that a phone relying on its own TP-MR is noticed.
        self._references = itertools.count(200)
        self._groups = itertools.count(1)
        self._output = bytearray()
        self._reset()

    def _reset(self):
        self.echo = True
        self.cmee = self.creg = self.clip = self.csms = self.ccwa = 0
        self.cnmi = [0, 0, 0, 0, 0]
        self._line = bytearray()
        self._prompt = None
        self._unsolicited = []
        self._awaiting = None
        # Set while an SMS command has no result. Compared by identity, so that a
        # timer from before a reset does nothing.
        self._sending = None
        self._held_input = bytearray()

    # Link and time

    def connected(self):
        """The phone powered on or the modem came back: settings return to defaults."""
        with self.lock:
            self._reset()
            self._output.clear()
            self.call = self.waiting = None
            self.link_up = True
            self.record.add("connected")

    def disconnected(self):
        with self.lock:
            self.link_up = False
            self.call = self.waiting = None
            self._reset()
            self.record.add("disconnected")

    def take_output(self) -> bytes:
        with self.lock:
            out = bytes(self._output)
            self._output.clear()
            return out

    def _after(self, seconds, action):
        heapq.heappush(self._timers, (self.clock() + seconds, next(self._ids), action))
        self.wake()

    def next_deadline(self) -> float | None:
        with self.lock:
            return self._timers[0][0] if self._timers else None

    def tick(self):
        with self.lock:
            while self._timers and self._timers[0][0] <= self.clock():
                heapq.heappop(self._timers)[2]()

    def _send(self, *lines):
        if self.link_up:
            for line in lines:
                self._output += f"\r\n{line}\r\n".encode("latin-1")
            self.wake()

    def _announce(self, *lines):
        """Unsolicited lines wait while the phone is entering a PDU."""
        if self._prompt is not None:
            self._unsolicited += lines
        else:
            self._send(*lines)

    # The other party and the network

    def ring(self, number: str | None = None, silent_clip: bool = False):
        """Call the phone. No number means withheld; `silent_clip` omits +CLIP too."""
        with self.lock:
            if number is not None:
                self._check(number)
            if not self._can_call() or not self.link_up:
                raise Refused("The phone is not reachable")
            call = Call(number or "", True, "incoming", silent_clip)
            if self.call:
                if self.call.state != "active" or self.waiting or not self.ccwa:
                    raise Refused("The phone is busy")
                call.state = "waiting"
                self.waiting = call
                self.record.add("rang", number=call.number, waiting=True)
                self._announce(self._waiting_line(call))
                return
            self.call = call
            self.record.add("rang", number=call.number, waiting=False)
            self._ring(call)

    def _waiting_line(self, call):
        if not call.number:
            return '+CCWA: "",128,1,,1'
        tail = "" if self.short_ccwa else ","
        return f'+CCWA: "{call.number}",{gsm.number_type(call.number)},1{tail}'

    def hang_up_waiting(self):
        """The second caller gives up. 3GPP defines no result code for this."""
        with self.lock:
            if not self.waiting:
                raise Refused("There is no waiting call")
            self.waiting = None

    def _promote(self):
        """A waiting call starts ringing when the first one has gone."""
        if self.waiting and not self.call:
            self.call, self.waiting = self.waiting, None
            self.call.state = "incoming"
            self._ring(self.call)

    def _ring(self, call):
        if self.call is not call or call.state != "incoming":
            return
        lines = ["RING"]
        if self.clip and not call.silent_clip:
            lines.append(
                f'+CLIP: "{call.number}",{gsm.number_type(call.number)}'
                if call.number
                else '+CLIP: "",128,,,,1'
            )
        self._announce(*lines)
        self._after(self.ring_interval, lambda: self._ring(call))

    def hang_up(self, silent: bool = False):
        """The other party ends the call. `silent` omits the result code while ringing."""
        with self.lock:
            if not self.call:
                raise Refused("There is no call")
            self._release("normal call clearing", None if silent else "NO CARRIER")

    def answer(self):
        with self.lock:
            if not self.call or self.call.incoming or self.call.state == "active":
                raise Refused("The phone is not calling")
            self.call.state = "active"
            self.record.add("answered_by_network", number=self.call.number)

    def busy(self):
        self._fail_dial("user busy", "BUSY")

    def refuse(self):
        self._fail_dial("call rejected", "NO CARRIER")

    def _fail_dial(self, cause, line):
        with self.lock:
            if not self.call or self.call.incoming or self.call.state == "active":
                raise Refused("The phone is not calling")
            self._release(cause, line)

    def _release(self, cause, line):
        call, self.call, self.cause = self.call, None, cause
        self.record.add("released", number=call.number, cause=cause, state=call.state)
        if line:
            self._announce(line)
        self._promote()

    def on_dial(self, action: str, after: float = 2.0, caller: str = "+15550199"):
        """What happens when the phone calls.

        manual waits for answer(), busy() or refuse(). fail ends before alerting.
        collide has `caller` ring the phone just as it dials.
        """
        if action not in (
            "manual", "answer", "busy", "refuse", "ignore", "fail", "collide",
        ):  # fmt: skip
            raise Refused(f"Unknown call plan {action!r}")
        self._check(caller)
        with self.lock:
            self.dial_plan = (action, after, caller)

    def drop_network(self, state: str = "searching", call_first: bool = False):
        with self.lock:
            if state not in ("searching", "denied"):
                raise Refused(f"Unknown lost state {state!r}")
            self.waiting = None
            if self.call and call_first:
                self._release("network out of order", "NO CARRIER")
            self._register(state)
            if self.call:
                self._release("network out of order", "NO CARRIER")

    def restore_network(self, state: str = "home"):
        with self.lock:
            if state not in ("home", "roaming", "sms_only", "sms_only_roaming"):
                raise Refused(f"Unknown registered state {state!r}")
            self._register(state)
            self._pump()

    def _register(self, state):
        changed, self.registration = self.registration != state, state
        if changed and self.creg:
            self._announce(f"+CREG: {CREG[state]}")

    def _registered(self):
        """Good enough for SMS."""
        return self.sim_ready and self.registration not in ("searching", "denied")

    def _can_call(self):
        return self._registered() and self.registration in ("home", "roaming")

    def set_signal(self, rssi: int):
        """0 to 31, or 99 for unknown (TS 27.007 8.5)."""
        if rssi not in (*range(32), 99):
            raise Refused("Signal is 0 to 31, or 99")
        with self.lock:
            self.signal = rssi

    def set_position(self, latitude, longitude, accuracy_m, when: int):
        """Give a fix in degrees. South and west are negative. `when` is Unix time."""
        if (
            not -90 <= latitude <= 90
            or not -180 <= longitude <= 180
            or not 0 <= accuracy_m < 2**32
            or when < 0
        ):
            raise Refused("Not a position")
        with self.lock:
            self.fix = (latitude, longitude, int(accuracy_m), int(when))

    def lose_position(self):
        with self.lock:
            self.fix = None

    @staticmethod
    def _check(number):
        try:
            gsm.check_number(number)
        except ValueError as error:
            raise Refused(str(error)) from None

    def deliver_sms(
        self, number, text, parts=None, named=False, when=None, wide_reference=False
    ) -> list[int]:
        """Queue a message and return the ID of each queued part.

        `named` sends from a name such as "LittleBank" instead of a number.
        `parts` picks the order: [2, 1] reorders, [1, 1, 2] repeats, [1] loses.
        """
        if not named:
            self._check(number)
        with self.lock:
            try:
                tpdus = gsm.deliver(
                    number,
                    text,
                    when or datetime.now(timezone.utc).astimezone(),
                    next(self._groups) % 256,
                    wide_reference,
                    named,
                )
            except ValueError as error:
                raise Refused(str(error)) from None
            order = parts if parts is not None else range(1, len(tpdus) + 1)
            if any(not 1 <= index <= len(tpdus) for index in order):
                raise Refused(f"The message has {len(tpdus)} parts")
            items = [
                Item(next(self._ids), "sms", tpdus[i - 1], number) for i in order
            ]
            self.queue += items
            self._pump()
            return [item.id for item in items]

    def deliver_raw(self, tpdu: bytes) -> int:
        """Queue any octets, for malformed input tests."""
        with self.lock:
            item = Item(next(self._ids), "sms", tpdu, "")
            self.queue.append(item)
            self._pump()
            return item.id

    def on_send(self, action="accept", report="delivered", report_after=1.0, code=38):
        """What happens to messages from the phone.

        action: accept, reject (with a +CMS ERROR code) or ignore.
        report: delivered, failed, hold, a TP-Status number, or None to withhold.
        """
        if action not in ("accept", "reject", "ignore"):
            raise Refused(f"Unknown send plan {action!r}")
        if not (report is None or report in REPORTS or report == "hold"
                or type(report) is int and 0 <= report <= 255):  # fmt: skip
            raise Refused(f"Unknown report {report!r}")
        with self.lock:
            self.send_plan = Sending(action, report, report_after, code)

    def release_reports(self, status: int = 0):
        with self.lock:
            held, self.held = self.held, []
            for submitted in held:
                self._report(*submitted, status)

    def _report(self, reference, number, sent, status):
        tpdu = gsm.status_report(
            reference, number, sent, datetime.now(timezone.utc).astimezone(), status
        )
        self.queue.append(Item(next(self._ids), "report", tpdu, number))
        self._pump()

    def _pump(self):
        """Hand over the next queued TPDU if the phone can take it."""
        while (
            self.queue
            and self.link_up
            and self._registered()
            and self._awaiting is None
            and self._prompt is None
            and self.queue[0].retry_at <= self.clock()
        ):
            item = self.queue[0]
            route = self.cnmi[1] if item.kind == "sms" else self.cnmi[3]
            direct = 2 if item.kind == "sms" else 1
            if route == 0:
                return
            if route != direct:
                self._store(item)
                continue
            pdu = gsm_service_centre() + item.tpdu
            name = "+CMT: ," if item.kind == "sms" else "+CDS: "
            self._send(f"{name}{len(item.tpdu)}\r\n{pdu.hex().upper()}")
            self.record.add("pushed", id=item.id, what=item.kind)
            if self.csms:
                self._awaiting = item
                self._after(self.acknowledge_within, lambda: self._expire(item))
            else:
                self.queue.popleft()

    def _store(self, item):
        self.queue.popleft()
        index = next(i for i in itertools.count(1) if i not in self.stored)
        self.stored[index] = [0, item]
        code = "+CMTI" if item.kind == "sms" else "+CDSI"
        self.record.add("stored", id=item.id, index=index)
        self._announce(f'{code}: "ME",{index}')

    def _expire(self, item):
        if self._awaiting is item:
            # TS 27.005 4.6: without an acknowledgement, routing is switched off.
            self._awaiting = None
            self.cnmi[1] = self.cnmi[3] = 0
            self.record.add(f"{item.kind}_unacknowledged", id=item.id)

    def _acknowledge(self, positive):
        item, self._awaiting = self._awaiting, None
        if item is None:
            raise CommandError("+CMS ERROR: 340")
        if positive:
            self.queue.popleft()
            self.record.add(
                f"{item.kind}_acknowledged", id=item.id, number=item.number
            )
        else:
            item.retry_at = self.clock() + self.retry_after
            self.record.add(f"{item.kind}_refused", id=item.id, number=item.number)
            self._after(self.retry_after, self._pump)

    # The phone's side of the AT interface

    def feed(self, data: bytes):
        with self.lock:
            for at, octet in enumerate(data):
                if self._deaf():
                    self._held_input += data[at:]
                    text = data[at:].decode("latin-1")
                    self.record.add("held_input", text=text)
                    break
                self._octet(octet)

    def _deaf(self):
        return self.silent_while_sending and self._sending and self._prompt is None

    def _listen_again(self):
        """Take what arrived meanwhile, as a serial buffer would hand it over."""
        held, self._held_input = bytes(self._held_input), bytearray()
        for at, octet in enumerate(held):
            if self._deaf():
                self._held_input += held[at:]
                break
            self._octet(octet)

    def _octet(self, octet):
        if self.echo and self.link_up:
            self._output.append(octet)
            self.wake()
        if self._prompt is not None:
            if octet in (0x1A, 0x1B):
                self._finish_prompt(octet == 0x1A)
            elif len(self._line) < MAX_LINE:
                self._line.append(octet)
        elif octet == 0x0D:
            line = self._line.decode("latin-1").strip()
            self._line.clear()
            self._command(line)
        elif octet in (0x08, 0x7F):
            del self._line[-1:]
        elif octet >= 0x20 and len(self._line) < MAX_LINE:
            self._line.append(octet)

    def _finish_prompt(self, submit):
        length, self._prompt = self._prompt, None
        text = self._line.decode("latin-1").strip()
        self._line.clear()
        if submit:
            self._submit(length, text)
        else:
            self._sending = None
            self._send("OK")
        waiting, self._unsolicited = self._unsolicited, []
        self._send(*waiting)
        self._pump()

    def _command(self, line):
        # V.250: anything before the last "AT" prefix is noise.
        match = re.search(r"AT(?!.*AT[+DEHZ])", line, re.IGNORECASE)
        if not match:
            return
        body = line[match.end() :]
        self.record.add("command", text="AT" + body)
        result = "OK"
        try:
            for command in split_commands(body):
                result = self._one(command)
        except CommandError as error:
            result = str(error)
        if result:
            self._send(result)
        self._pump()

    def _cme(self, code):
        return CommandError(f"+CME ERROR: {code}" if self.cmee else "ERROR")

    def _one(self, command) -> str | None:
        name, mark, value = re.fullmatch(
            r"(\+[A-Za-z0-9]+|D(?=.*)|[&]?[A-Za-z]|.)(=\?|\?|=)?(.*)",
            command,
            re.IGNORECASE | re.DOTALL,
        ).groups()
        name, mark = name.upper(), mark or ""
        if name == "D":
            return self._dial(mark + value)
        handler = {
            "+CPIN": self._cpin, "+CIMI": self._cimi, "+CREG": self._creg, "+CSQ": self._csq,
            "+CLIP": self._clip, "+CMEE": self._cmee, "+CMGF": self._cmgf,
            "+CSMS": self._csms, "+CNMI": self._cnmi, "+CNMA": self._cnma,
            "+CMGS": self._cmgs, "+CLCC": self._clcc, "+CHUP": self._hang,
            "+CEER": self._ceer, "+VTS": self._tone, "+CMGR": self._cmgr,
            "+CMGL": self._cmgl, "+CMGD": self._cmgd, "+LGNSS": self._lgnss,
            "+CCWA": self._ccwa, "+CHLD": self._chld,
            "A": self._answer, "H": self._hang,
        }.get(name)  # fmt: skip
        if handler:
            return handler(mark, value.strip())
        if name == "E" and value in ("", "0", "1"):
            self.echo = value == "1"
            return "OK"
        if (name, value) in {("V", "1"), ("Q", "0"), ("Z", ""), ("Z", "0"), ("&F", "")}:
            return "OK"
        self.record.add("unknown_command", text="AT" + command)
        raise CommandError("ERROR")

    def _setting(self, name, mark, value, attribute, allowed):
        if mark == "?":
            self._send(f"{name}: {getattr(self, attribute)}")
        elif mark == "=?":
            self._send(f"{name}: ({','.join(map(str, allowed))})")
        elif mark == "=" and value.isdecimal() and int(value) in allowed:
            setattr(self, attribute, int(value))
        else:
            raise CommandError("ERROR")
        return "OK"

    def _cmee(self, mark, value):
        return self._setting("+CMEE", mark, value, "cmee", (0, 1))

    def _clip(self, mark, value):
        if mark == "?":
            self._send(f"+CLIP: {self.clip},1")
            return "OK"
        return self._setting("+CLIP", mark, value, "clip", (0, 1))

    def _ccwa(self, mark, value):
        return self._setting("+CCWA", mark, value, "ccwa", (0, 1))

    def _chld(self, mark, value):
        if (mark, value) != ("=", "0"):
            raise self._cme(4)
        if not self.waiting:
            raise self._cme(3)
        self.record.add("waiting_rejected", number=self.waiting.number)
        self.waiting = None
        return "OK"

    def _cpin(self, mark, value):
        if mark != "?":
            raise CommandError("ERROR")
        if not self.sim_ready:
            raise self._cme(10)
        self._send("+CPIN: READY")
        return "OK"

    def _cimi(self, mark, value):
        if mark:
            return "OK" if mark == "=?" else "ERROR"
        if not self.sim_ready:
            raise self._cme(10)
        self._send(self.imsi)
        return "OK"

    def _creg(self, mark, value):
        if mark == "?":
            self._send(f"+CREG: {self.creg},{CREG[self.registration]}")
            return "OK"
        return self._setting("+CREG", mark, value, "creg", (0, 1))

    def _csq(self, mark, value):
        if mark:
            raise CommandError("ERROR")
        self._send(f"+CSQ: {self.signal if self._registered() else 99},99")
        return "OK"

    def _cmgf(self, mark, value):
        if mark == "?":
            self._send("+CMGF: 0")
        elif (mark, value) != ("=", "0"):
            raise CommandError("+CMS ERROR: 303" if value == "1" else "ERROR")
        return "OK"

    def _csms(self, mark, value):
        if mark == "?":
            self._send(f"+CSMS: {self.csms},1,1,{self.broadcast}")
        elif mark == "=" and value in ("0", "1"):
            self.csms = int(value)
            self._send(f"+CSMS: 1,1,{self.broadcast}")
        else:
            raise CommandError("ERROR")
        return "OK"

    def _cnmi(self, mark, value):
        if mark == "?":
            self._send("+CNMI: " + ",".join(map(str, self.cnmi)))
            return "OK"
        fields = value.split(",")
        allowed = [(0, 1, 2), (0, 1, 2), (0,), (0, 1, 2), (0, 1)]
        if mark != "=" or len(fields) > 5:
            raise CommandError("ERROR")
        chosen = list(self.cnmi)
        for index, text in enumerate(fields):
            if text and (not text.isdecimal() or int(text) not in allowed[index]):
                raise CommandError("+CMS ERROR: 303")
            chosen[index] = int(text) if text else chosen[index]
        self.cnmi = chosen
        return "OK"

    def _cnma(self, mark, value):
        if (mark, value) not in {("", ""), ("=", "0"), ("=", "1"), ("=", "2")}:
            raise CommandError("+CMS ERROR: 304")
        self._acknowledge(value != "2")
        return "OK"

    def _dial(self, text):
        match = re.fullmatch(r"[TP]?(\+?[0-9*#]{1,20});", text.replace(" ", ""), re.I)
        if not match:
            raise self._cme(27)
        number = match[1]
        self.record.add("dial_attempt", number=number, emergency=number in EMERGENCY)
        if self.call:
            raise self._cme(3)
        emergency = number in EMERGENCY
        limited = self.registration != "searching"
        if not self._can_call() and not (emergency and limited):
            self.record.add("dial_failed", number=number)
            if self.cmee:
                raise self._cme(30)
            return "NO CARRIER"
        action, after, caller = self.dial_plan
        if action == "collide" and not emergency:
            self.record.add("dial_failed", number=number)
            self.ring(caller)
            return "NO CARRIER"
        call = self.call = Call(number, False, "dialing")
        self.record.add("dialed", number=number, emergency=emergency)
        if action != "fail":
            self._after(self.alert_after, lambda: self._alert(call))
        ending = {
            "answer": (after, self.answer),
            "busy": (after, self.busy),
            "refuse": (after, self.refuse),
            "fail": (after, lambda: self._fail_dial("no route", "NO CARRIER")),
            "ignore": (
                self.no_answer_after,
                lambda: self._fail_dial("no answer from user", "NO ANSWER"),
            ),
        }.get(action)
        if ending:
            self._after(ending[0], lambda: self._settle(call, ending[1]))
        return "OK"

    def _alert(self, call):
        if self.call is call and call.state == "dialing":
            call.state = "alerting"

    def _settle(self, call, action):
        if self.call is call and call.state in ("dialing", "alerting"):
            action()

    def _answer(self, mark, value):
        if not self.call or self.call.state != "incoming":
            return "NO CARRIER"
        self.call.state = "active"
        self.record.add("answered_by_phone", number=self.call.number)
        return "OK"

    def _hang(self, mark, value):
        if self.call and self.refuse_hang_up > 0:
            self.refuse_hang_up -= 1
            self.record.add("hang_up_refused", number=self.call.number)
            raise CommandError("ERROR")
        call, self.call = self.call, None
        if call:
            rejected = call.state == "incoming"
            self.record.add(
                "rejected_by_phone" if rejected else "ended_by_phone",
                number=call.number,
                state=call.state,
            )
            self._after(0.5, self._promote)
        return "OK"

    def _clcc(self, mark, value):
        states = {"active": 0, "dialing": 2, "alerting": 3, "incoming": 4, "waiting": 5}
        for index, call in enumerate((self.call, self.waiting), 1):
            if call:
                number = (
                    f'"{call.number}",{gsm.number_type(call.number)}'
                    if call.number
                    else '"",128,,,1'
                )
                self._send(
                    f"+CLCC: {index},{int(call.incoming)},{states[call.state]},"
                    f"0,0,{number}"
                )
        return "OK"

    def _ceer(self, mark, value):
        self._send(f"+CEER: {self.cause}")
        return "OK"

    def _tone(self, mark, value):
        digit = value.strip('"')
        if mark != "=" or not re.fullmatch(r"[0-9*#A-D]", digit):
            raise CommandError("ERROR")
        if not self.call or self.call.state != "active":
            raise self._cme(3)
        self.record.add("tone", digit=digit)
        return "OK"

    def _lgnss(self, mark, value):
        if mark != "?" or not self.receiver_present:
            raise CommandError("ERROR")
        self.record.add("position_read", found=self.fix is not None)
        if self.fix is None:
            self._send("+LGNSS: 0")
        else:
            # Rounding first and adding zero avoids "-0.000000".
            north, east = (round(value, 6) + 0.0 for value in self.fix[:2])
            self._send(f"+LGNSS: 1,{north:.6f},{east:.6f},{self.fix[2]},{self.fix[3]}")
        return "OK"

    def _cmgs(self, mark, value):
        if mark != "=" or not value.isdecimal() or not 1 <= int(value) <= 164:
            raise CommandError("+CMS ERROR: 304")
        self._sending = token = object()

        def prompt():
            if self._sending is token:
                self._prompt = int(value)
                self._line.clear()
                self._output += b"\r\n> "
                self.wake()
                self._listen_again()

        self._later(self.prompt_delay, prompt)
        return None

    def _later(self, seconds, action):
        self._after(seconds, action) if seconds else action()

    def _submit(self, length, text):
        try:
            raw = bytes.fromhex(text)
            tpdu = raw[1 + raw[0] :] if raw else b""
            if len(tpdu) != length:
                raise ValueError("The length does not match the PDU")
            message = gsm.parse_submit(tpdu)
        except ValueError as error:
            self.record.add("bad_pdu", reason=str(error), text=text)
            self._sending = None
            self._send("+CMS ERROR: 304")
            return
        plan = self.send_plan
        self.record.add(
            "sms_submitted",
            number=message.number,
            text=message.text,
            part=message.part,
            parts=message.parts,
            outcome=plan.action,
        )
        token = self._sending

        def finish():
            if self._sending is not token:
                return
            if not self._registered():
                self._send("+CMS ERROR: 331")
            elif plan.action == "reject":
                self._send(f"+CMS ERROR: {plan.code}")
            elif plan.action == "accept":
                self._accept(message, plan)
            if plan.action != "ignore":
                self._sending = None
                self._listen_again()

        self._later(self.result_delay, finish)

    def _accept(self, message, plan):
        reference = next(self._references) % 256
        self._send(f"+CMGS: {reference}", "OK")
        key = (message.number, message.group, message.parts)
        texts = self.partials.setdefault(key, {}) if message.parts > 1 else {}
        texts[message.part] = message.text
        if len(texts) == message.parts:
            self.partials.pop(key, None)
            self.record.add(
                "sms_sent",
                number=message.number,
                text="".join(texts[i] for i in sorted(texts)),
                parts=message.parts,
            )
        if not message.wants_report or plan.report is None:
            return
        sent = (reference, message.number, datetime.now(timezone.utc).astimezone())
        if plan.report == "hold":
            self.held.append(sent)
        else:
            status = REPORTS.get(plan.report, plan.report)
            self._after(plan.report_after, lambda: self._report(*sent, status))

    def _entry(self, value):
        if not value.isdecimal() or int(value) not in self.stored:
            raise CommandError("+CMS ERROR: 321")
        return self.stored[int(value)]

    def _cmgr(self, mark, value):
        entry = self._entry(value)
        pdu = gsm_service_centre() + entry[1].tpdu
        self._send(f"+CMGR: {entry[0]},,{len(entry[1].tpdu)}\r\n{pdu.hex().upper()}")
        entry[0] = 1
        return "OK"

    def _cmgl(self, mark, value):
        wanted = {"": (0,), "0": (0,), "1": (1,), "4": (0, 1)}.get(value)
        if wanted is None:
            raise CommandError("+CMS ERROR: 304")
        for index, entry in sorted(self.stored.items()):
            if entry[0] in wanted:
                pdu = gsm_service_centre() + entry[1].tpdu
                self._send(
                    f"+CMGL: {index},{entry[0]},,{len(entry[1].tpdu)}\r\n"
                    f"{pdu.hex().upper()}"
                )
                entry[0] = 1
        return "OK"

    def _cmgd(self, mark, value):
        item = self._entry(value)[1]
        del self.stored[int(value)]
        self.record.add("deleted_from_modem", id=item.id, number=item.number)
        return "OK"


def gsm_service_centre() -> bytes:
    """The service centre field counts octets, not digits (TS 24.011 8.2.5.1)."""
    body = gsm.address(SERVICE_CENTRE)[1:]
    return bytes([len(body)]) + body


def split_commands(body: str) -> list[str]:
    """Split a command line at semicolons, and basic commands at each letter."""
    out, rest = [], body.strip()
    while rest:
        if rest[0] in "dD":
            end = rest.find(";") + 1 or len(rest)
            out.append(rest[:end])
            rest = rest[end:]
        elif rest[0] == "+":
            command = re.match(r'(?:"[^"]*"?|[^";])*', rest)[0]
            out.append(command)
            rest = rest[len(command) + 1 :]
        else:
            command = re.match(r"&?.\d*", rest, re.DOTALL)[0]
            out.append(command)
            rest = rest[len(command) :]
        rest = rest.lstrip()
    return out
