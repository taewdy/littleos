"""TEL-001: every call the person asks for reaches the network, which decides."""

import json
from dataclasses import dataclass
from itertools import product
from pathlib import Path

NETWORKS = ("home", "sms_only", "denied", "searching", "no_sim")


@dataclass(frozen=True)
class Dialling:
    number: str
    network: str

    @property
    def name(self):
        return f"dial-{self.number}-{self.network}"


def cases(dataset: Path) -> list[Dialling]:
    data = json.loads(dataset.read_text(encoding="utf-8"))
    if data.keys() != {"numbers", "networks"} or not all(data.values()):
        raise ValueError("Expected nonempty numbers and networks")
    if not set(data["networks"]) <= set(NETWORKS):
        raise ValueError("Unknown network state")
    if not all(n and set(n) <= set("0123456789*#") for n in data["numbers"]):
        raise ValueError("Expected numbers that can be typed on the keypad")
    return [Dialling(*pair) for pair in product(data["numbers"], data["networks"])]


def scenario(phone, case: Dialling, references) -> None:
    """Given a phone in the selected network state
    When the person types the number and presses the green key
    Then exactly that number reaches the modem, whatever the phone thinks of the network
    And a refusal is shown, or a carried call can be ended with the red key.
    """
    given_network(phone, case.network)
    home = phone.show("home")
    phone.press(*case.number)
    phone.show("number typed")
    mark = phone.record.mark()
    phone.press("call")
    attempt = phone.record.wait("dial_attempt", 10, since=mark)
    if attempt.number != case.number:
        raise AssertionError(f"Dialled {attempt.number!r}, not {case.number!r}")
    if phone.record.find("dialed", since=mark):
        phone.show("calling")
        phone.press("end")
        phone.record.wait("ended_by_phone", 5, since=mark, number=case.number)
    else:
        phone.record.wait("dial_failed", 5, since=mark, number=case.number)
        phone.changed_from(home)
        screen = phone.show("refused")
        references.check(f"dial-refused-{case.number}", screen, phone.results)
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
