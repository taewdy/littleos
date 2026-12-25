"""A small prompt for playing the network and the other party."""

import time

from modem import Modem, Refused
from record import show

HELP = """Calls
  ring [NUMBER]            call the phone, without a number to withhold it
  hangup                   end the call, or give up while ringing
  answer | busy | refuse   respond while the phone is calling
  dial-plan PLAN [SECONDS] manual, answer, busy, refuse, ignore, fail or collide
Messages
  sms NUMBER TEXT          send a message, long ones in parts
  sms-from NAME TEXT       send from a name instead of a number
  sms-parts 2,1 NUMBER TEXT   choose which parts arrive, in what order
  send-plan PLAN           delivered, failed, withheld, hold, reject or ignore
  release                  send the held delivery reports
  slow PROMPT RESULT [silent]   seconds an SMS takes, deaf to all else if silent
Network and position
  signal 0-31              99 for unknown
  network STATE            home, roaming, sms_only, searching or denied
  fix LATITUDE LONGITUDE [METRES] | nofix
  unplug | plug            remove or return the modem
Other
  log | help | quit"""


class Console:
    def __init__(self, modem: Modem, simulator=None, show_line=print):
        self.modem, self.simulator, self.show_line = modem, simulator, show_line
        self.commands = {
            "ring": lambda a: modem.ring(a.strip() or None),
            "hangup": lambda a: modem.hang_up(),
            "answer": lambda a: modem.answer(),
            "busy": lambda a: modem.busy(),
            "refuse": lambda a: modem.refuse(),
            "dial-plan": self._dial_plan,
            "sms": lambda a: modem.deliver_sms(*split(a, 2)),
            "sms-from": lambda a: modem.deliver_sms(*split(a, 2), named=True),
            "sms-parts": self._parts,
            "send-plan": self._send_plan,
            "release": lambda a: modem.release_reports(),
            "slow": self._slow,
            "signal": lambda a: modem.set_signal(int(a)),
            "network": self._network,
            "fix": self._fix,
            "nofix": lambda a: modem.lose_position(),
            "unplug": lambda a: self._link("unplug"),
            "plug": lambda a: self._link("plug_in"),
            "log": lambda a: show_line(modem.record.summary()),
            "help": lambda a: show_line(HELP),
            "quit": None,
        }
        modem.record.listeners.append(self._event)

    def _event(self, event):
        # The phone polls constantly, so raw commands would bury everything else.
        if event.kind not in ("command", "pushed"):
            self.show_line(f"  [{show(event)}]")

    def run(self, line: str) -> bool:
        """Do one command. False means the person wants to leave."""
        name, _, rest = line.lstrip().partition(" ")
        name = name.strip()
        if name == "quit":
            return False
        if name and name not in self.commands:
            self.show_line(f"Unknown command {name!r}. Try help.")
        elif name:
            try:
                self.commands[name](rest)
            except (Refused, ValueError, TypeError) as error:
                self.show_line(f"Not done: {error}")
        return True

    def _dial_plan(self, rest):
        plan, *after = rest.split()
        self.modem.on_dial(plan, *(float(value) for value in after))

    def _slow(self, rest):
        prompt, result, *silent = rest.split()
        if silent not in ([], ["silent"]):
            raise ValueError("Say silent or nothing")
        self.modem.prompt_delay, self.modem.result_delay = float(prompt), float(result)
        self.modem.silent_while_sending = bool(silent)

    def _parts(self, rest):
        order, number, text = split(rest, 3)
        self.modem.deliver_sms(
            number, text, parts=[int(index) for index in order.split(",")]
        )

    def _send_plan(self, rest):
        plans = {
            "delivered": {}, "failed": {"report": "failed"},
            "withheld": {"report": None}, "hold": {"report": "hold"},
            "reject": {"action": "reject"}, "ignore": {"action": "ignore"},
        }  # fmt: skip
        if rest.strip() not in plans:
            raise ValueError(f"choose one of {', '.join(plans)}")
        self.modem.on_send(**plans[rest.strip()])

    def _network(self, rest):
        state = rest.strip()
        if state in ("searching", "denied"):
            self.modem.drop_network(state)
        else:
            self.modem.restore_network(state)

    def _fix(self, rest):
        fields = rest.split()
        if len(fields) not in (2, 3):
            raise ValueError("give a latitude, a longitude and optionally metres")
        metres = int(fields[2]) if len(fields) == 3 else 10
        self.modem.set_position(
            float(fields[0]), float(fields[1]), metres, int(time.time())
        )

    def _link(self, action):
        if self.simulator is None:
            raise ValueError("no link here")
        getattr(self.simulator, action)()


def split(text: str, count: int) -> list[str]:
    """Split off leading words and keep the last field exactly as typed."""
    fields = text.split(" ", count - 1)
    if len(fields) != count or not all(fields):
        raise ValueError("something is missing. Try help.")
    return fields
