"""TEL-001: every call the person asks for reaches the network, which decides."""

import json
from dataclasses import dataclass
from itertools import product
from pathlib import Path

from person import CLOCK, KEYPAD, WAYS, Person

NETWORKS = ("home", "sms_only", "denied", "searching", "no_sim")


@dataclass(frozen=True)
class Dialling:
    number: str
    network: str
    way: str = KEYPAD

    @property
    def name(self):
        return f"dial-{self.number}-{self.network}-{self.way}"


def cases(dataset: Path) -> list[Dialling]:
    data = json.loads(dataset.read_text(encoding="utf-8"))
    if data.keys() != {"numbers", "networks"} or not all(data.values()):
        raise ValueError("Expected nonempty numbers and networks")
    if not set(data["networks"]) <= set(NETWORKS):
        raise ValueError("Unknown network state")
    if not all(n and set(n) <= set("0123456789*#") for n in data["numbers"]):
        raise ValueError("Expected numbers that can be typed on the keypad")
    everything = product(data["numbers"], data["networks"], WAYS)
    return [Dialling(*choice) for choice in everything]


def scenario(phone, case: Dialling, references) -> None:
    """Given a phone in the selected network state
    When the person types the number and calls
    Then exactly that number reaches the modem, whatever the phone thinks of the network
    And a refusal is shown, or a carried call can be ended.
    """
    given_network(phone, case.network)
    person = Person(phone, case.way)
    phone.show("home")
    person.dial(case.number)
    phone.show("number typed")
    mark = phone.record.mark()
    person.call()
    attempt = phone.record.wait("dial_attempt", 10, since=mark)
    if attempt.number != case.number:
        raise AssertionError(f"Dialled {attempt.number!r}, not {case.number!r}")
    if phone.record.find("dialed", since=mark):
        phone.show("calling")
        person.end_call()
        phone.record.wait("ended_by_phone", 5, since=mark, number=case.number)
    else:
        phone.record.wait("dial_failed", 5, since=mark, number=case.number)
        name = f"dial-refused-{case.number}-{case.network}"
        phone.look(references, name, ("didn't go through", case.number), [CLOCK])
    phone.record.never("dial_attempt", 1, since=phone.record.mark())
    phone.check()


def given_network(phone, network: str):
    if network == "no_sim":
        phone.modem.sim_ready = False
    elif network in ("denied", "searching"):
        phone.modem.drop_network(network)
    elif network != "home":
        phone.modem.restore_network(network)
    phone.switch_on()
    # The last command of the start sequence in docs/architecture/modem.md.
    phone.record.wait("command", 20, text="AT+CLCC")
    phone.first_picture()
